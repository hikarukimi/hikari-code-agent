//! 配置加载。
//!
//! MVP 只走环境变量[`Config::from_env`] 读取全部配置项，

use std::env;
use std::path::{Path, PathBuf};

use crate::error::ConfigError;

/// MiniMax 默认 API 端点（global）。
const DEFAULT_API_BASE: &str = "https://api.minimax.io";

/// 默认模型。
const DEFAULT_MODEL: &str = "MiniMax-M2.5";

/// 默认主循环步数上限。
const DEFAULT_MAX_STEPS: usize = 20;

/// LLM 协议选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Anthropic,
    OpenAi,
}

impl Protocol {
    /// 从字符串解析（大小写不敏感）。无法识别返回 `None`。
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "anthropic" => Some(Protocol::Anthropic),
            "openai" => Some(Protocol::OpenAi),
            _ => None,
        }
    }
}

/// 运行时配置。由 [`Config::from_env`] 从环境变量组装。
#[derive(Debug, Clone)]
pub struct Config {
    pub api_key: String,
    pub api_base: String,
    pub model: String,
    pub max_steps: usize,
    /// LLM 协议（决定构造哪个 client）。
    pub protocol: Protocol,
    /// 已绝对化的 workspace 根目录，满足工具层路径沙箱前置条件。
    pub workspace_dir: PathBuf,
}

impl Config {
    /// 从环境变量加载配置。
    ///
    /// - `MINIMAX_API_KEY`（必填，缺失 → [`ConfigError::MissingApiKey`]）
    /// - `MINIMAX_API_BASE`（默认 `https://api.minimax.io`）
    /// - `MINIMAX_MODEL`（默认 `MiniMax-M2.5`）
    /// - `HIKARI_MAX_STEPS`（默认 20；解析失败静默回退默认值）
    /// - `HIKARI_WORKSPACE`（默认进程当前目录）
    pub fn from_env() -> Result<Self, ConfigError> {
        let api_key = env::var("MINIMAX_API_KEY").map_err(|_| ConfigError::MissingApiKey)?;

        let api_base =
            env::var("MINIMAX_API_BASE").unwrap_or_else(|_| DEFAULT_API_BASE.to_string());
        let model = env::var("MINIMAX_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_string());

        // 解析失败（拼错、非数字）静默回退默认值，不因一个环境变量阻断启动。
        let max_steps = env::var("HIKARI_MAX_STEPS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(DEFAULT_MAX_STEPS);

        // 无法识别的协议名静默回退 Anthropic（保持既有默认行为）。
        let protocol = env::var("HIKARI_PROTOCOL")
            .ok()
            .and_then(|s| Protocol::parse(&s))
            .unwrap_or(Protocol::Anthropic);

        let raw_workspace = env::var("HIKARI_WORKSPACE").unwrap_or_default();
        let cwd = env::current_dir()?;
        let workspace_dir = absolutize(&cwd, &raw_workspace);

        Ok(Self {
            api_key,
            api_base,
            model,
            max_steps,
            protocol,
            workspace_dir,
        })
    }
}

/// 把 workspace 原始值解析为绝对路径。
fn absolutize(cwd: &Path, raw: &str) -> PathBuf {
    if raw.is_empty() {
        return cwd.to_path_buf();
    }
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CWD: &str = "/home/user/proj";

    #[test]
    fn empty_workspace_falls_back_to_cwd() {
        assert_eq!(absolutize(Path::new(CWD), ""), PathBuf::from(CWD));
    }

    #[test]
    fn relative_workspace_joins_cwd() {
        assert_eq!(
            absolutize(Path::new(CWD), "sub/ws"),
            PathBuf::from("/home/user/proj/sub/ws")
        );
    }

    #[test]
    fn absolute_workspace_used_as_is() {
        assert_eq!(
            absolutize(Path::new(CWD), "/srv/data"),
            PathBuf::from("/srv/data")
        );
    }

    #[test]
    fn protocol_parses_case_insensitively() {
        assert_eq!(Protocol::parse("anthropic"), Some(Protocol::Anthropic));
        assert_eq!(Protocol::parse("OpenAI"), Some(Protocol::OpenAi));
        assert_eq!(Protocol::parse("  openai  "), Some(Protocol::OpenAi));
    }

    #[test]
    fn protocol_unknown_is_none() {
        assert_eq!(Protocol::parse("gemini"), None);
        assert_eq!(Protocol::parse(""), None);
    }
}
