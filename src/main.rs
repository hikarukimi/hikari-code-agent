use std::env;

use hikari_agent::llm::{AnthropicClient, LlmClient};
use hikari_agent::schema::{Message, Role};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let Ok(api_key) = env::var("MINIMAX_API_KEY") else {
        eprintln!("未设置 MINIMAX_API_KEY，跳过真实调用。");
        eprintln!("用法：");
        eprintln!("  export MINIMAX_API_KEY=sk-...");
        eprintln!("  export MINIMAX_API_BASE=https://api.minimax.io   # 可选，默认 global");
        eprintln!("  cargo run");
        return Ok(());
    };

    let api_base =
        env::var("MINIMAX_API_BASE").unwrap_or_else(|_| "https://api.minimax.io".to_string());
    let model = env::var("MINIMAX_MODEL").unwrap_or_else(|_| "MiniMax-M2.5".to_string());

    let client = AnthropicClient::new(api_key, &api_base, model);
    eprintln!("→ endpoint: {}", client.endpoint());

    let messages = vec![
        Message::new(Role::System, "你是一个简洁的中文助手。"),
        Message::new(Role::User, "用一句话介绍 Rust 的所有权机制。"),
    ];

    let resp = client.generate(&messages, &[]).await?;

    if let Some(thinking) = &resp.thinking {
        println!("🧠 thinking:\n{thinking}\n");
    }
    println!("🤖 content:\n{}\n", resp.content);
    println!("finish_reason: {}", resp.finish_reason);
    if let Some(usage) = resp.usage {
        println!(
            "usage: prompt={}, completion={}, total={}",
            usage.prompt_tokens, usage.completion_tokens, usage.total_tokens
        );
    }

    Ok(())
}
