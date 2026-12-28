use std::collections::HashMap;
use std::time::{Duration, Instant};

/// 检测到交互式卸载确认窗口后的倒计时时长。
/// 保留一段可见窗口让用户能完整看清流程并随时手动接管。
pub const AUTO_CLICK_COUNTDOWN: Duration = Duration::from_secs(5);

/// 同一按钮两次自动代点击之间的最小冷却时间，防止静态弹窗连点。
const CLICK_COOLDOWN: Duration = Duration::from_secs(3);

/// 同一按钮最多允许自动代点击的次数，避免异常弹窗陷入死循环。
const MAX_CLICKS_PER_BUTTON: u32 = 2;

/// 对按钮文本做归一化：去掉加速符 `&`、箭头、标点和首尾空白并转小写。
pub fn normalize_button_label(raw: &str) -> String {
    raw.chars()
        .filter(|ch| !matches!(ch, '&' | '>' | '<' | '›' | '«' | '»' | '…' | '.' | ':' | '：'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// 判断一个按钮文本是否属于“安全推进卸载流程”的确认按钮。
/// 黑名单优先，绝不点击取消、否、上一步、重试或立即重启类按钮。
pub fn is_safe_confirm_button(raw: &str) -> bool {
    let normalized = normalize_button_label(raw);
    if normalized.is_empty() {
        return false;
    }

    const BLOCKED_EXACT: &[&str] = &[
        "cancel",
        "no",
        "abort",
        "retry",
        "ignore",
        "back",
        "previous",
        "skip",
        "reboot",
        "restart",
        "取消",
        "否",
        "中止",
        "重试",
        "忽略",
        "上一步",
        "返回",
        "跳过",
        "重启",
        "立即重启",
        "重新启动",
        "稍后重启",
    ];
    if BLOCKED_EXACT.contains(&normalized.as_str()) {
        return false;
    }

    const BLOCKED_CONTAINS: &[&str] = &[
        "cancel",
        "abort",
        "retry",
        "reboot",
        "restart",
        "取消",
        "中止",
        "重试",
        "重启",
        "重新启动",
        "上一步",
        "不卸载",
        "don't",
        "do not",
    ];
    if BLOCKED_CONTAINS
        .iter()
        .any(|needle| normalized.contains(needle))
    {
        return false;
    }

    const ALLOWED_EXACT: &[&str] = &[
        "uninstall",
        "remove",
        "next",
        "yes",
        "ok",
        "okay",
        "continue",
        "i agree",
        "agree",
        "accept",
        "close",
        "finish",
        "done",
        "卸载",
        "移除",
        "删除",
        "下一步",
        "是",
        "确定",
        "确认",
        "继续",
        "我同意",
        "同意",
        "接受",
        "关闭",
        "完成",
    ];
    ALLOWED_EXACT.contains(&normalized.as_str())
}

/// 比较候选按钮的优先级：优先点卸载/下一步/确认，其次才是关闭/完成。
fn button_priority(raw: &str) -> u8 {
    let normalized = normalize_button_label(raw);
    match normalized.as_str() {
        "uninstall" | "卸载" | "remove" | "移除" | "删除" => 100,
        "i agree" | "agree" | "accept" | "我同意" | "同意" | "接受" => 90,
        "next" | "下一步" | "continue" | "继续" => 85,
        "yes" | "是" | "ok" | "okay" | "确定" | "确认" => 80,
        "finish" | "完成" | "done" => 60,
        "close" | "关闭" => 50,
        _ => 10,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ButtonKey {
    window_hwnd: isize,
    button_hwnd: isize,
}

#[derive(Debug)]
struct PendingTarget {
    key: ButtonKey,
    window_title: String,
    button_label: String,
    discovered_at: Instant,
    last_logged_remaining: Option<u64>,
}

#[derive(Debug)]
struct ClickHistory {
    count: u32,
    last_clicked_at: Instant,
}

/// 交互式卸载窗口的倒计时自动代点击状态机。
/// 仅在属于目标卸载进程树（Job Object 或 root PID）的窗口上工作。
#[derive(Debug)]
pub struct InteractiveAutoClicker {
    countdown: Duration,
    pending: Option<PendingTarget>,
    clicked: HashMap<ButtonKey, ClickHistory>,
}

impl Default for InteractiveAutoClicker {
    fn default() -> Self {
        Self::new(AUTO_CLICK_COUNTDOWN)
    }
}

impl InteractiveAutoClicker {
    pub fn new(countdown: Duration) -> Self {
        Self {
            countdown,
            pending: None,
            clicked: HashMap::new(),
        }
    }

    #[cfg(windows)]
    pub fn tick(
        &mut self,
        job_handle: Option<windows::Win32::Foundation::HANDLE>,
        root_pid: u32,
    ) {
        let now = Instant::now();
        let Some(candidate) = find_best_candidate(job_handle, root_pid) else {
            // 用户可能已经手动点击或关闭了弹窗：清除挂起倒计时。
            if let Some(prev) = self.pending.take() {
                tracing::info!(
                    window = %prev.window_title,
                    button = %prev.button_label,
                    "交互式卸载确认窗口已消失，取消自动代点击倒计时"
                );
            }
            return;
        };

        // 检查冷却与最大点击次数，避免对同一按钮反复触发。
        if let Some(history) = self.clicked.get(&candidate.key) {
            if history.count >= MAX_CLICKS_PER_BUTTON {
                return;
            }
            if now.duration_since(history.last_clicked_at) < CLICK_COOLDOWN {
                return;
            }
        }

        let needs_reset = self
            .pending
            .as_ref()
            .is_none_or(|current| current.key != candidate.key);
        if needs_reset {
            let secs = self.countdown.as_secs().max(1);
            tracing::info!(
                window = %candidate.window_title,
                button = %candidate.button_label,
                countdown_secs = secs,
                "检测到交互式卸载确认窗口「{}」，{} 秒后将自动点击「{}」（您也可以随时手动操作）",
                candidate.window_title,
                secs,
                candidate.button_label
            );
            self.pending = Some(PendingTarget {
                key: candidate.key,
                window_title: candidate.window_title,
                button_label: candidate.button_label,
                discovered_at: now,
                last_logged_remaining: Some(secs),
            });
            return;
        }

        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        let elapsed = now.duration_since(pending.discovered_at);
        if elapsed < self.countdown {
            let remaining = self.countdown.saturating_sub(elapsed).as_secs() + 1;
            if pending.last_logged_remaining != Some(remaining) {
                pending.last_logged_remaining = Some(remaining);
                tracing::info!(
                    window = %pending.window_title,
                    button = %pending.button_label,
                    remaining_secs = remaining,
                    "交互式卸载自动代点击倒计时：{} 秒后点击「{}」",
                    remaining,
                    pending.button_label
                );
            }
            return;
        }

        // 倒计时归零，执行安全按钮点击（仅对目标按钮发送 BM_CLICK，不抢夺鼠标/键盘焦点）。
        let target_key = pending.key.clone();
        let target_window = pending.window_title.clone();
        let target_label = pending.button_label.clone();
        self.pending = None;

        if send_button_click(target_key.window_hwnd, target_key.button_hwnd) {
            let entry = self.clicked.entry(target_key).or_insert(ClickHistory {
                count: 0,
                last_clicked_at: now,
            });
            entry.count = entry.count.saturating_add(1);
            entry.last_clicked_at = now;
            tracing::info!(
                window = %target_window,
                button = %target_label,
                attempt = entry.count,
                "已自动代点击交互式卸载确认按钮「{}」（窗口：{}）",
                target_label,
                target_window
            );
        }
    }
}

#[cfg(windows)]
#[derive(Debug, Clone)]
struct CandidateButton {
    key: ButtonKey,
    window_title: String,
    button_label: String,
    priority: u8,
}

#[cfg(windows)]
fn read_window_text(hwnd: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW};

    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buffer = vec![0u16; (len as usize).saturating_add(1)];
    let written = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    if written <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..written as usize])
}

#[cfg(windows)]
fn read_class_name(hwnd: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;

    let mut buffer = vec![0u16; 128];
    let written = unsafe { GetClassNameW(hwnd, &mut buffer) };
    if written <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..written as usize])
}

#[cfg(windows)]
fn process_belongs_to_target(
    pid: u32,
    job_handle: Option<windows::Win32::Foundation::HANDLE>,
    root_pid: u32,
) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == root_pid {
        return true;
    }
    let Some(job) = job_handle else {
        return false;
    };

    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::JobObjects::IsProcessInJob;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    let Ok(proc_handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return false;
    };
    let mut in_job = windows::core::BOOL::from(false);
    let ok = unsafe { IsProcessInJob(proc_handle, Some(job), &mut in_job) }.is_ok();
    unsafe {
        let _ = CloseHandle(proc_handle);
    }
    ok && in_job.as_bool()
}

#[cfg(windows)]
struct EnumWindowsState {
    job_handle: Option<windows::Win32::Foundation::HANDLE>,
    root_pid: u32,
    best: Option<CandidateButton>,
}

#[cfg(windows)]
struct EnumChildrenState {
    window_hwnd: isize,
    window_title: String,
    best: Option<CandidateButton>,
}

#[cfg(windows)]
fn is_window_enabled(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongW, GWL_STYLE, WS_DISABLED};

    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) };
    (style as u32 & WS_DISABLED.0) == 0
}

#[cfg(windows)]
unsafe extern "system" fn enum_child_proc(
    hwnd: windows::Win32::Foundation::HWND,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::core::BOOL {
    use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

    let state = unsafe { &mut *(lparam.0 as *mut EnumChildrenState) };
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || !is_window_enabled(hwnd) {
        return windows::core::BOOL::from(true);
    }

    let class_name = read_class_name(hwnd);
    if !class_name.eq_ignore_ascii_case("Button") {
        return windows::core::BOOL::from(true);
    }

    let label = read_window_text(hwnd);
    if !is_safe_confirm_button(&label) {
        return windows::core::BOOL::from(true);
    }

    let priority = button_priority(&label);
    let should_replace = state
        .best
        .as_ref()
        .is_none_or(|current| priority > current.priority);
    if should_replace {
        state.best = Some(CandidateButton {
            key: ButtonKey {
                window_hwnd: state.window_hwnd,
                button_hwnd: hwnd.0 as isize,
            },
            window_title: state.window_title.clone(),
            button_label: label.replace('&', "").trim().to_string(),
            priority,
        });
    }

    windows::core::BOOL::from(true)
}

#[cfg(windows)]
unsafe extern "system" fn enum_top_window_proc(
    hwnd: windows::Win32::Foundation::HWND,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::core::BOOL {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, GetWindowThreadProcessId, IsWindowVisible,
    };

    let state = unsafe { &mut *(lparam.0 as *mut EnumWindowsState) };
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || !is_window_enabled(hwnd) {
        return windows::core::BOOL::from(true);
    }

    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if !process_belongs_to_target(pid, state.job_handle, state.root_pid) {
        return windows::core::BOOL::from(true);
    }

    let window_title = read_window_text(hwnd);
    let mut child_state = EnumChildrenState {
        window_hwnd: hwnd.0 as isize,
        window_title,
        best: None,
    };
    let _ = unsafe {
        EnumChildWindows(
            Some(hwnd),
            Some(enum_child_proc),
            LPARAM((&mut child_state as *mut EnumChildrenState) as isize),
        )
    };

    if let Some(candidate) = child_state.best {
        let should_replace = state
            .best
            .as_ref()
            .is_none_or(|current| candidate.priority > current.priority);
        if should_replace {
            state.best = Some(candidate);
        }
    }

    windows::core::BOOL::from(true)
}

#[cfg(windows)]
fn find_best_candidate(
    job_handle: Option<windows::Win32::Foundation::HANDLE>,
    root_pid: u32,
) -> Option<CandidateButton> {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::EnumWindows;

    let mut state = EnumWindowsState {
        job_handle,
        root_pid,
        best: None,
    };
    let _ = unsafe {
        EnumWindows(
            Some(enum_top_window_proc),
            LPARAM((&mut state as *mut EnumWindowsState) as isize),
        )
    };
    state.best
}

#[cfg(windows)]
fn send_button_click(window_hwnd: isize, button_hwnd: isize) -> bool {
    use core::ffi::c_void;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        IsWindow, IsWindowVisible, SendMessageW, BM_CLICK,
    };

    let win = HWND(window_hwnd as *mut c_void);
    let btn = HWND(button_hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(win)) }.as_bool() || !unsafe { IsWindow(Some(btn)) }.as_bool() {
        return false;
    }
    if !unsafe { IsWindowVisible(btn) }.as_bool() || !is_window_enabled(btn) {
        return false;
    }
    unsafe {
        let _ = SendMessageW(btn, BM_CLICK, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_accelerator_and_arrows() {
        assert_eq!(normalize_button_label("&Uninstall"), "uninstall");
        assert_eq!(normalize_button_label("&Next >"), "next");
        assert_eq!(normalize_button_label("卸载(&U)..."), "卸载(u)");
        assert_eq!(normalize_button_label("关闭 "), "关闭");
    }

    #[test]
    fn allows_safe_confirm_buttons() {
        for label in [
            "&Uninstall",
            "Uninstall",
            "卸载",
            "&Next >",
            "下一步",
            "&Yes",
            "是",
            "OK",
            "确定",
            "&Close",
            "关闭",
            "Finish",
            "完成",
            "I &Agree",
        ] {
            assert!(is_safe_confirm_button(label), "expected allowed: {label}");
        }
    }

    #[test]
    fn blocks_cancel_retry_and_reboot_buttons() {
        for label in [
            "Cancel",
            "&Cancel",
            "取消",
            "&No",
            "否",
            "Abort",
            "Retry",
            "重试",
            "< &Back",
            "上一步",
            "Reboot now",
            "Restart",
            "立即重启",
            "稍后重启",
            "Do not uninstall",
        ] {
            assert!(!is_safe_confirm_button(label), "expected blocked: {label}");
        }
    }

    #[test]
    fn prioritizes_uninstall_over_close() {
        assert!(button_priority("&Uninstall") > button_priority("&Close"));
        assert!(button_priority("下一步") > button_priority("完成"));
    }
}
