# 使用 Rust 重写 Mini-Agent

参考实现 [MiniMax-AI/Mini-Agent](https://github.com/MiniMax-AI/Mini-Agent) 是 Python，我们选择用 **Rust** 重写。核心动机是借重写过程深入学习 Rust，并在每个切片中寻找原版的优化点；Rust 的所有权、trait、`Result` 与 tokio 异步模型会强制显式化 Python 里被运行时隐藏的并发、错误处理与抽象机制。代价是放弃成熟的 `anthropic` / `openai` / `mcp` Python SDK 生态，部分客户端需要手写。

## Considered Options

- **Go**：与用户深耕的 Eino(Go Agent 框架)可互相印证，goroutine/channel 对照 asyncio 是绝佳学习样本。放弃，因为它已是用户强项，学习增量小。
- **TypeScript**：SDK 生态最齐全、async/await 与原版心智最接近。放弃，因为它对用户也不算新，且偏向 Web/ACP 延伸而非底层学习。
- **Python(忠实移植)**：摩擦最小、可逐文件对照。放弃，因为"重写"会退化为抄写，学习与发现优化点的深度有限。
- **Rust(选中)**：学习增量最大，强制理解显式所有权与并发；可与 Eino 的设计哲学对比。
