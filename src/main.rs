//! 可执行入口。S0 阶段仅验证 crate 能构建与链接；
//! 真正的 CLI 交互循环在 S4（`cli.rs`）实现。

fn main() {
    println!("hikari-agent skeleton (S0) — build OK");
}
