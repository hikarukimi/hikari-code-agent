//! 文件工具：read / write / edit。
//!
//! 三个工具各自持有 `workspace: PathBuf`，共享调用模块内的
//! [`resolve_in_workspace`] 做路径沙箱校验。
//! 词法归一化（零文件系统 IO）+ workspace 前缀校验，软链防护推迟。

use std::path::{Component, Path, PathBuf};

use crate::error::ToolError;

/// 按词法折叠路径中的 `.` 与 `..`，不触碰文件系统。
///
/// `..` 用 `PathBuf::pop` 弹栈；栈空或已在根时 `pop` 是 no-op，
/// 因此无法越过根目录，这正是沙箱所需。`RootDir` / `Prefix`
/// 经 `as_os_str` 原样压回，保持绝对性。
fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// 把工具收到的路径解析为 workspace 内的绝对路径。
///
/// 相对路径 join 到 `workspace`，绝对路径原样取用；随后词法归一化并做
/// **逐组件**前缀校验（`Path::starts_with`，避免 `/work` 误配 `/work2`）。
/// 逃逸返回 `ToolError::Exec`，文案带上原始路径供模型自我修正。
///
/// 前置条件：`workspace` 须为绝对路径（由 config/main 层保证）。
pub(crate) fn resolve_in_workspace(workspace: &Path, path: &str) -> Result<PathBuf, ToolError> {
    let input = Path::new(path);
    let combined = if input.is_absolute() {
        input.to_path_buf()
    } else {
        workspace.join(input)
    };

    let normalized = lexical_normalize(&combined);
    let root = lexical_normalize(workspace);

    if normalized.starts_with(&root) {
        Ok(normalized)
    } else {
        Err(ToolError::Exec(format!("path escapes workspace: {path}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WS: &str = "/work";

    fn resolve(path: &str) -> Result<PathBuf, ToolError> {
        resolve_in_workspace(Path::new(WS), path)
    }

    #[test]
    fn relative_path_joins_workspace() {
        assert_eq!(resolve("a.txt").unwrap(), PathBuf::from("/work/a.txt"));
        assert_eq!(
            resolve("sub/a.txt").unwrap(),
            PathBuf::from("/work/sub/a.txt")
        );
    }

    #[test]
    fn curdir_segment_is_dropped() {
        assert_eq!(resolve("./a.txt").unwrap(), PathBuf::from("/work/a.txt"));
    }

    #[test]
    fn parent_within_workspace_stays_inside() {
        // /work/sub/../a.txt → /work/a.txt
        assert_eq!(
            resolve("sub/../a.txt").unwrap(),
            PathBuf::from("/work/a.txt")
        );
    }

    #[test]
    fn parent_escape_is_rejected() {
        let err = resolve("../etc/passwd").unwrap_err();
        assert!(matches!(err, ToolError::Exec(_)));
    }

    #[test]
    fn deep_parent_escape_is_rejected() {
        // /work/a/../../etc → /etc，越界
        let err = resolve("a/../../etc").unwrap_err();
        assert!(matches!(err, ToolError::Exec(_)));
    }

    #[test]
    fn absolute_inside_workspace_ok() {
        assert_eq!(
            resolve("/work/sub/a.txt").unwrap(),
            PathBuf::from("/work/sub/a.txt")
        );
    }

    #[test]
    fn absolute_outside_workspace_rejected() {
        let err = resolve("/etc/passwd").unwrap_err();
        assert!(matches!(err, ToolError::Exec(_)));
    }

    #[test]
    fn sibling_prefix_is_not_a_false_match() {
        // /work/../work2/a → /work2/a，逐组件比较下不应被 /work 前缀误配
        let err = resolve("../work2/a").unwrap_err();
        assert!(matches!(err, ToolError::Exec(_)));
    }
}
