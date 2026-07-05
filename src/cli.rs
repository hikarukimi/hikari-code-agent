//! 交互式 CLI。
//!
//! stdin 多轮 REPL：读一行 → Agent 执行一个 Turn → 回看本 Turn 新增消息打印
//! 工具调用过程→ 打印最终答复。

use std::io::{self, Write};

use crate::agent::Agent;
use crate::llm::LlmClient;
use crate::schema::{Content, Message, Role};

/// 工具结果在 CLI 上的最大显示字符数（仅影响呈现，消息历史仍存全文）。
const TOOL_OUTPUT_DISPLAY_LIMIT: usize = 500;

/// 启动 REPL，阻塞直到读到空行或 EOF（Ctrl-D）退出。
pub async fn run_repl<C: LlmClient>(mut agent: Agent<C>) -> anyhow::Result<()> {
    let stdin = io::stdin();
    loop {
        print!("\n> ");
        io::stdout().flush()?;

        let mut line = String::new();
        if stdin.read_line(&mut line)? == 0 {
            break; // EOF
        }
        let input = line.trim();
        if input.is_empty() {
            break;
        }

        // 记录本 Turn 起点，run 结束后据此回看新增消息。
        let mark = agent.messages().len();
        agent.push_user(input);

        let result = agent.run().await;

        let trace = render_turn(&agent.messages()[mark..]);
        if !trace.is_empty() {
            println!("{trace}");
        }
        match result {
            Ok(answer) => println!("\n{answer}"),
            Err(e) => eprintln!("\n[错误] {e}"),
        }
    }
    Ok(())
}

/// 把本 Turn 新增的消息渲染成可读的过程文本。
///
fn render_turn(turn: &[Message]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for msg in turn {
        match msg.role {
            Role::Assistant => {
                // 无工具调用 = 最终答复，留给调用方单独打印。
                let Some(calls) = &msg.tool_calls else {
                    continue;
                };
                if let Some(thinking) = &msg.thinking {
                    lines.push(format!("· 思考: {thinking}"));
                }
                if let Content::Text(t) = &msg.content {
                    let t = t.trim();
                    if !t.is_empty() {
                        lines.push(format!("· {t}"));
                    }
                }
                for call in calls {
                    lines.push(format!(
                        "· 调用 {}({})",
                        call.function.name, call.function.arguments
                    ));
                }
            }
            Role::Tool => {
                if let Content::Text(t) = &msg.content {
                    lines.push(format!("  -> {}", truncate(t, TOOL_OUTPUT_DISPLAY_LIMIT)));
                }
            }
            _ => {}
        }
    }
    lines.join("\n")
}

/// 按字符数截断（UTF-8 安全），超长时附省略标记。
fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let head: String = s.chars().take(max).collect();
        format!("{head}...（输出已截断）")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{FunctionCall, ToolCall};

    fn assistant_calling(name: &str, thinking: Option<&str>) -> Message {
        Message {
            role: Role::Assistant,
            content: Content::Text(String::new()),
            thinking: thinking.map(Into::into),
            tool_calls: Some(vec![ToolCall {
                id: "c1".into(),
                call_type: "function".into(),
                function: FunctionCall {
                    name: name.into(),
                    arguments: serde_json::json!({ "path": "a.txt" }),
                },
            }]),
            tool_call_id: None,
            name: None,
        }
    }

    /// assistant 的思考与工具调用都应出现在 trace 中。
    #[test]
    fn renders_thinking_and_tool_call() {
        let turn = vec![assistant_calling("read_file", Some("先看文件"))];
        let out = render_turn(&turn);
        assert!(out.contains("思考: 先看文件"), "实际: {out}");
        assert!(out.contains("调用 read_file"), "实际: {out}");
        assert!(out.contains("a.txt"), "实际: {out}");
    }

    /// tool 结果消息应渲染为缩进的结果行。
    #[test]
    fn renders_tool_result() {
        let turn = vec![Message::tool_result("c1", "read_file", "文件内容")];
        let out = render_turn(&turn);
        assert!(out.contains("-> 文件内容"), "实际: {out}");
    }

    /// 无工具调用的 assistant（最终答复）应被跳过，避免与单独打印重复。
    #[test]
    fn skips_final_assistant_without_tool_calls() {
        let turn = vec![Message::new(Role::Assistant, "这是最终答复")];
        assert_eq!(render_turn(&turn), "");
    }

    /// 用户消息不进入 trace。
    #[test]
    fn skips_user_message() {
        let turn = vec![Message::new(Role::User, "用户输入")];
        assert_eq!(render_turn(&turn), "");
    }

    /// 超长工具输出按字符截断并附标记。
    #[test]
    fn truncate_marks_long_output() {
        let long = "x".repeat(600);
        let out = truncate(&long, 500);
        assert!(out.ends_with("（输出已截断）"), "实际尾部: {out}");
        assert!(out.chars().count() < 600);
    }

    /// 短输出原样返回。
    #[test]
    fn truncate_keeps_short_output() {
        assert_eq!(truncate("短", 500), "短");
    }
}
