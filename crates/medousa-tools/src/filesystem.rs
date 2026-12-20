//! Read-only access to a host-selected, handle-relative directory capability.
use super::*;
use medousa_store::{StorePath, StoreRoot};
use std::{io::Read, path::Path, sync::Arc};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ReadInput {
    path: String,
}

/// Opens an existing root without following symlinks. No model-supplied root,
/// writes, special files, hardlinks or unbounded reads are permitted.
pub fn read_only(root: &Path) -> Result<ToolSet, StasisError> {
    let root = Arc::new(StoreRoot::open_nofollow(root).map_err(failure)?);
    Ok(ToolSet::new().with(FunctionTool::with_context(
        "file_read",
        "Read UTF-8 text within the granted directory",
        move |input: ReadInput, context| {
            let root = root.clone();
            async move {
                context.check_cancelled()?;
                let path = StorePath::parse(&input.path).map_err(failure)?;
                // Read-only blocking operation, bounded to one regular file. Dropping
                // the waiter cannot revoke an already-started OS read.
                tokio::task::spawn_blocking(move || {
                    context.check_cancelled()?;
                    let file = root.open_regular_read_file(&path).map_err(failure)?;
                    let mut bytes = Vec::new();
                    file.take(32769).read_to_end(&mut bytes).map_err(failure)?;
                    if bytes.len() > 32768 {
                        return Err(failure("file exceeds 32 KiB"));
                    }
                    String::from_utf8(bytes).map_err(failure)
                })
                .await
                .map_err(failure)?
            }
        },
    )))
}
