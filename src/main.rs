//! 入口：组装 config → 工具 → Agent，交给 CLI 的 REPL。

use std::path::Path;

use hikari_agent::agent::Agent;
use hikari_agent::cli::run_repl;
use hikari_agent::config::{Config, Protocol};
use hikari_agent::llm::{AnthropicClient, AnyClient, OpenAiClient};
use hikari_agent::tools::ToolRegistry;
use hikari_agent::tools::bash::BashTool;
use hikari_agent::tools::file::{EditTool, ReadTool, WriteTool};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("配置加载失败: {e}");
            eprintln!("用法：");
            eprintln!("  export MINIMAX_API_KEY=sk-...");
            eprintln!("  export MINIMAX_API_BASE=https://api.minimax.io   # 可选");
            eprintln!("  export HIKARI_PROTOCOL=anthropic|openai          # 可选，默认 anthropic");
            eprintln!("  export HIKARI_WORKSPACE=/path/to/dir             # 可选，默认当前目录");
            eprintln!("  cargo run");
            return Ok(());
        }
    };

    // 按协议构造对应 client，统一装进 AnyClient 供 Agent 泛型持有。
    let client = match config.protocol {
        Protocol::Anthropic => AnyClient::Anthropic(AnthropicClient::new(
            &config.api_key,
            &config.api_base,
            &config.model,
        )),
        Protocol::OpenAi => AnyClient::OpenAi(OpenAiClient::new(
            &config.api_key,
            &config.api_base,
            &config.model,
        )),
    };
    eprintln!("→ protocol: {:?}", config.protocol);
    eprintln!("→ endpoint: {}", client.endpoint());
    eprintln!("→ workspace: {}", config.workspace_dir.display());
    eprintln!("→ model: {} | max_steps: {}", config.model, config.max_steps);
    eprintln!("输入任务开始，空行或 Ctrl-D 退出。");

    let ws = &config.workspace_dir;
    let mut tools = ToolRegistry::new();
    tools.register(Box::new(ReadTool::new(ws)));
    tools.register(Box::new(WriteTool::new(ws)));
    tools.register(Box::new(EditTool::new(ws)));
    tools.register(Box::new(BashTool::new(ws)));

    let system_prompt = build_system_prompt(&config.workspace_dir);
    let agent = Agent::new(client, system_prompt, tools, config.max_steps);

    run_repl(agent).await
}

/// 组装含 workspace 信息的 system prompt。
///
/// 纯函数（workspace 由调用方注入），离线可测。workspace 注入归 main 层，
/// Agent 不持有 workspace（见 ADR-0006 决策 3）。
fn build_system_prompt(workspace: &Path) -> String {
    format!(
        "你是 Hikari，一个运行在命令行的编码助手。\
         你的工作目录是 {}。\
         你可以用 read_file/write_file/edit_file 读写文件，用 bash 执行命令。\
         所有相对路径都相对工作目录解析，不要访问工作目录之外的路径。\
         完成任务后用简洁的中文回复。",
        workspace.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_prompt_embeds_workspace() {
        let prompt = build_system_prompt(Path::new("/home/user/proj"));
        assert!(prompt.contains("/home/user/proj"));
        assert!(prompt.contains("read_file"));
        assert!(prompt.contains("bash"));
    }
}
