//! bash 工具：前台执行 shell 命令。

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use tokio::process::Command;

use super::Tool;
use crate::error::ToolError;

/// 默认命令超时时间。
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// 前台 shell 命令执行工具。命令在 `workspace` 目录下、经 `sh -c` 运行。
pub struct BashTool {
    workspace: PathBuf,
    timeout: Duration,
}

#[derive(Deserialize)]
struct BashArgs {
    command: String,
}

impl BashTool {
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        Self {
            workspace: workspace.into(),
            timeout: DEFAULT_TIMEOUT,
        }
    }

    /// 覆盖默认超时。
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

#[async_trait]
impl Tool for BashTool {
    fn name(&self) -> &str {
        "bash"
    }

    fn description(&self) -> &str {
        "在 workspace 目录下执行一条 shell 命令（经 sh -c）。\
         返回退出码与 stdout/stderr。非零退出码不代表工具失败——\
         那是命令本身的结果，请据此判断。"
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "command": { "type": "string", "description": "要执行的 shell 命令" }
            },
            "required": ["command"]
        })
    }

    async fn execute(&self, args: serde_json::Value) -> Result<String, ToolError> {
        let args: BashArgs = serde_json::from_value(args)?;

        // kill_on_drop：超时丢弃 future 时连带杀掉子进程，防僵尸。
        let child = Command::new("sh")
            .arg("-c")
            .arg(&args.command)
            .current_dir(&self.workspace)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| ToolError::Exec(format!("无法启动命令: {e}")))?;

        match tokio::time::timeout(self.timeout, child.wait_with_output()).await {
            // 进程正常退出：无论退出码都走 Ok。
            Ok(Ok(output)) => Ok(format_output(
                output.status.code(),
                &output.stdout,
                &output.stderr,
            )),
            // 等待子进程本身失败（罕见 IO 错误）。
            Ok(Err(e)) => Err(ToolError::Io(e)),
            // 超时：future 在此被丢弃 → kill_on_drop 杀子进程。
            Err(_) => Err(ToolError::Exec(format!(
                "命令超时（{}s）",
                self.timeout.as_secs()
            ))),
        }
    }
}

/// 把退出码与输出格式化成模型可解读的结构化文本。
///
/// 纯函数，离线可测。退出码为 `None`（被信号终止）时标记为 `signal`。
fn format_output(code: Option<i32>, stdout: &[u8], stderr: &[u8]) -> String {
    let code_str = code.map_or_else(|| "signal".to_string(), |c| c.to_string());
    let mut s = format!("exit code: {code_str}");

    let out = String::from_utf8_lossy(stdout);
    let out = out.trim_end();
    if !out.is_empty() {
        s.push_str("\n--- stdout ---\n");
        s.push_str(out);
    }

    let err = String::from_utf8_lossy(stderr);
    let err = err.trim_end();
    if !err.is_empty() {
        s.push_str("\n--- stderr ---\n");
        s.push_str(err);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws() -> PathBuf {
        std::env::temp_dir()
    }

    /// 退出码 0 + stdout 应原样呈现。
    #[tokio::test]
    async fn echo_succeeds_with_stdout() {
        let out = BashTool::new(ws())
            .execute(serde_json::json!({ "command": "echo hello" }))
            .await
            .unwrap();
        assert!(out.starts_with("exit code: 0"), "实际: {out}");
        assert!(out.contains("hello"), "实际: {out}");
    }

    /// 非零退出码走 Ok，文本中携带退出码（不被当成工具失败）。
    #[tokio::test]
    async fn nonzero_exit_is_ok_with_code() {
        let out = BashTool::new(ws())
            .execute(serde_json::json!({ "command": "exit 3" }))
            .await
            .unwrap();
        assert!(out.contains("exit code: 3"), "实际: {out}");
    }

    /// stderr 应被分段捕获。
    #[tokio::test]
    async fn stderr_is_captured() {
        let out = BashTool::new(ws())
            .execute(serde_json::json!({ "command": "echo oops 1>&2" }))
            .await
            .unwrap();
        assert!(out.contains("--- stderr ---"), "实际: {out}");
        assert!(out.contains("oops"), "实际: {out}");
    }

    /// 超时走 Err，且子进程被 kill_on_drop 收割。
    #[tokio::test]
    async fn timeout_returns_err() {
        let err = BashTool::new(ws())
            .with_timeout(Duration::from_millis(50))
            .execute(serde_json::json!({ "command": "sleep 5" }))
            .await
            .unwrap_err();
        assert!(matches!(err, ToolError::Exec(_)));
    }

    /// 参数缺失 → BadArgs。
    #[tokio::test]
    async fn missing_command_is_bad_args() {
        let err = BashTool::new(ws())
            .execute(serde_json::json!({}))
            .await
            .unwrap_err();
        assert!(matches!(err, ToolError::BadArgs(_)));
    }

    /// format_output 纯函数：无输出时只剩退出码行。
    #[test]
    fn format_output_omits_empty_streams() {
        assert_eq!(format_output(Some(0), b"", b""), "exit code: 0");
    }

    /// format_output：信号终止（无退出码）标记为 signal。
    #[test]
    fn format_output_marks_signal() {
        let s = format_output(None, b"", b"");
        assert_eq!(s, "exit code: signal");
    }
}
