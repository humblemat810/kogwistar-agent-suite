use std::path::{Path, PathBuf};

use crate::errors::{SuiteError, SuiteResult};

#[derive(Debug, Clone)]
pub struct PatchTool {
    root: PathBuf,
}

impl PatchTool {
    pub fn new(root: impl AsRef<Path>) -> SuiteResult<Self> {
        Ok(Self {
            root: root.as_ref().canonicalize()?,
        })
    }

    fn resolve(&self, relative_path: &str) -> SuiteResult<PathBuf> {
        let target = self.root.join(relative_path).canonicalize()?;
        if target != self.root && !target.starts_with(&self.root) {
            return Err(SuiteError::Invalid(
                "workspace path escapes configured root".into(),
            ));
        }
        Ok(target)
    }

    pub fn apply_patch(
        &self,
        path: &str,
        old_text: &str,
        new_text: &str,
    ) -> SuiteResult<serde_json::Value> {
        let target = self.resolve(path)?;
        let content = std::fs::read_to_string(&target)?;
        if !content.contains(old_text) {
            return Err(SuiteError::Invalid("old text not found".into()));
        }
        std::fs::write(target, content.replacen(old_text, new_text, 1))?;
        Ok(serde_json::json!({
            "path": path,
            "old_text": old_text,
            "new_text": new_text,
        }))
    }
}
