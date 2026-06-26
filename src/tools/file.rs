//! 文件工具：read / write / edit。
//!
//! 三个工具各自持有 `workspace: PathBuf`
//! 共享 [`super::utils::resolve_in_workspace`]。

use std::path::PathBuf;

use async_trait::async_trait;
use serde::Deserialize;

use super::Tool;
use super::utils::resolve_in_workspace;
use crate::error::ToolError;

/// 读文件。带 1-based 行号输出，支持 offset/limit 分块。
pub struct ReadTool {
    workspace: PathBuf,
}

#[derive(Deserialize)]
struct ReadArgs {
    path: String,
    offset: Option<usize>,
    limit: Option<usize>,
}

impl ReadTool {
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        Self {
            workspace: workspace.into(),
        }
    }
}

#[async_trait]
impl Tool for ReadTool {
    fn name(&self) -> &str {
        "read_file"
    }

    fn description(&self) -> &str {
        "读取文件内容。输出每行带 1-based 行号，格式 '行号|内容'。\
         可用 offset/limit 读取大文件的指定区间。"
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "文件路径（绝对或相对 workspace）" },
                "offset": { "type": "integer", "description": "起始行号（1-based）" },
                "limit": { "type": "integer", "description": "读取行数，配合 offset 分块" }
            },
            "required": ["path"]
        })
    }

    async fn execute(&self, args: serde_json::Value) -> Result<String, ToolError> {
        let args: ReadArgs = serde_json::from_value(args)?;
        let path = resolve_in_workspace(&self.workspace, &args.path)?;
        let text = tokio::fs::read_to_string(&path).await?;

        let lines: Vec<&str> = text.lines().collect();
        // offset 越界静默钳位（忠实原版）。
        let start = args.offset.map(|o| o.saturating_sub(1)).unwrap_or(0).min(lines.len());
        let end = args
            .limit
            .map(|l| start + l)
            .unwrap_or(lines.len())
            .min(lines.len());

        let numbered = lines[start..end]
            .iter()
            .enumerate()
            .map(|(i, line)| format!("{:>6}|{}", start + i + 1, line))
            .collect::<Vec<_>>()
            .join("\n");
        Ok(numbered)
    }
}

/// 写文件。覆盖写，自动建父目录。
pub struct WriteTool {
    workspace: PathBuf,
}

#[derive(Deserialize)]
struct WriteArgs {
    path: String,
    content: String,
}

impl WriteTool {
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        Self {
            workspace: workspace.into(),
        }
    }
}

#[async_trait]
impl Tool for WriteTool {
    fn name(&self) -> &str {
        "write_file"
    }

    fn description(&self) -> &str {
        "把内容写入文件，完全覆盖已有内容。父目录不存在时自动创建。\
         修改已有文件应优先用 edit_file。"
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "文件路径（绝对或相对 workspace）" },
                "content": { "type": "string", "description": "完整写入内容（替换原有内容）" }
            },
            "required": ["path", "content"]
        })
    }

    async fn execute(&self, args: serde_json::Value) -> Result<String, ToolError> {
        let args: WriteArgs = serde_json::from_value(args)?;
        let path = resolve_in_workspace(&self.workspace, &args.path)?;
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(&path, &args.content).await?;
        Ok(format!("已写入 {}", path.display()))
    }
}

/// 编辑文件。精确字符串替换，忠实原版用全局替换。
pub struct EditTool {
    workspace: PathBuf,
}

#[derive(Deserialize)]
struct EditArgs {
    path: String,
    old_str: String,
    new_str: String,
}

impl EditTool {
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        Self {
            workspace: workspace.into(),
        }
    }
}

#[async_trait]
impl Tool for EditTool {
    fn name(&self) -> &str {
        "edit_file"
    }

    fn description(&self) -> &str {
        "对文件做精确字符串替换。old_str 必须能在文件中找到；\
         匹配到的全部位置都会被替换。编辑前应先 read_file。"
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "文件路径（绝对或相对 workspace）" },
                "old_str": { "type": "string", "description": "要查找替换的精确字符串" },
                "new_str": { "type": "string", "description": "替换后的字符串" }
            },
            "required": ["path", "old_str", "new_str"]
        })
    }

    async fn execute(&self, args: serde_json::Value) -> Result<String, ToolError> {
        let args: EditArgs = serde_json::from_value(args)?;
        let path = resolve_in_workspace(&self.workspace, &args.path)?;
        let content = tokio::fs::read_to_string(&path).await?;
        if !content.contains(&args.old_str) {
            return Err(ToolError::Exec(format!(
                "文件中未找到待替换文本: {}",
                args.old_str
            )));
        }
        let new_content = content.replace(&args.old_str, &args.new_str);
        tokio::fs::write(&path, new_content).await?;
        Ok(format!("已编辑 {}", path.display()))
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// 每个测试独占一个临时目录，避免相互干扰。
    fn temp_ws(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hikari_test_{}_{}",
            tag,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn write_then_read_roundtrip_with_line_numbers() {
        let ws = temp_ws("rw");
        let writer = WriteTool::new(&ws);
        let out = writer
            .execute(serde_json::json!({ "path": "note.txt", "content": "第一行\n第二行" }))
            .await
            .unwrap();
        assert!(out.contains("已写入"));

        let reader = ReadTool::new(&ws);
        let content = reader
            .execute(serde_json::json!({ "path": "note.txt" }))
            .await
            .unwrap();
        assert_eq!(content, "     1|第一行\n     2|第二行");
    }

    #[tokio::test]
    async fn write_creates_parent_dirs() {
        let ws = temp_ws("mkdir");
        let writer = WriteTool::new(&ws);
        writer
            .execute(serde_json::json!({ "path": "a/b/c.txt", "content": "x" }))
            .await
            .unwrap();
        assert!(ws.join("a/b/c.txt").exists());
    }

    #[tokio::test]
    async fn read_offset_and_limit_slice() {
        let ws = temp_ws("offset");
        WriteTool::new(&ws)
            .execute(serde_json::json!({ "path": "f.txt", "content": "a\nb\nc\nd\ne" }))
            .await
            .unwrap();
        let reader = ReadTool::new(&ws);
        // 从第 2 行起读 2 行 → b, c
        let out = reader
            .execute(serde_json::json!({ "path": "f.txt", "offset": 2, "limit": 2 }))
            .await
            .unwrap();
        assert_eq!(out, "     2|b\n     3|c");
    }

    #[tokio::test]
    async fn read_limit_beyond_eof_is_clamped() {
        let ws = temp_ws("clamp");
        WriteTool::new(&ws)
            .execute(serde_json::json!({ "path": "f.txt", "content": "a\nb" }))
            .await
            .unwrap();
        // limit 远超行数，应静默钳到末尾而非报错
        let out = ReadTool::new(&ws)
            .execute(serde_json::json!({ "path": "f.txt", "offset": 1, "limit": 999 }))
            .await
            .unwrap();
        assert_eq!(out, "     1|a\n     2|b");
    }

    #[tokio::test]
    async fn read_missing_file_errors() {
        let ws = temp_ws("missing");
        let err = ReadTool::new(&ws)
            .execute(serde_json::json!({ "path": "nope.txt" }))
            .await
            .unwrap_err();
        assert!(matches!(err, ToolError::Io(_)));
    }

    #[tokio::test]
    async fn edit_replaces_all_occurrences() {
        let ws = temp_ws("edit");
        WriteTool::new(&ws)
            .execute(serde_json::json!({ "path": "f.txt", "content": "foo foo bar" }))
            .await
            .unwrap();
        let out = EditTool::new(&ws)
            .execute(serde_json::json!({ "path": "f.txt", "old_str": "foo", "new_str": "baz" }))
            .await
            .unwrap();
        assert!(out.contains("已编辑"));
        let content = ReadTool::new(&ws)
            .execute(serde_json::json!({ "path": "f.txt" }))
            .await
            .unwrap();
        // 忠实原版：两处 foo 全替换
        assert_eq!(content, "     1|baz baz bar");
    }

    #[tokio::test]
    async fn edit_missing_old_str_errors() {
        let ws = temp_ws("editmiss");
        WriteTool::new(&ws)
            .execute(serde_json::json!({ "path": "f.txt", "content": "hello" }))
            .await
            .unwrap();
        let err = EditTool::new(&ws)
            .execute(serde_json::json!({ "path": "f.txt", "old_str": "xyz", "new_str": "q" }))
            .await
            .unwrap_err();
        assert!(matches!(err, ToolError::Exec(_)));
    }

    #[tokio::test]
    async fn bad_args_surface_as_decode_error() {
        let ws = temp_ws("badargs");
        // 缺 required 的 path 字段
        let err = ReadTool::new(&ws)
            .execute(serde_json::json!({ "offset": 1 }))
            .await
            .unwrap_err();
        assert!(matches!(err, ToolError::BadArgs(_)));
    }

    #[tokio::test]
    async fn escape_blocked_at_tool_layer() {
        let ws = temp_ws("escape");
        let err = ReadTool::new(&ws)
            .execute(serde_json::json!({ "path": "../../etc/passwd" }))
            .await
            .unwrap_err();
        assert!(matches!(err, ToolError::Exec(_)));
    }
}
