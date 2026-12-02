//! Expand generated operations into request paths.

use crate::SdkError;
use crate::generated::expand_path;
use crate::generated::ops::Operation;
use crate::transport::path_with_query;

pub fn op_path(op: &Operation, params: &[(&str, &str)]) -> Result<String, SdkError> {
    expand_path(op.path, params).map_err(SdkError::Transport)
}

pub fn op_path_query(
    op: &Operation,
    params: &[(&str, &str)],
    query: &[(&str, String)],
) -> Result<String, SdkError> {
    Ok(path_with_query(&op_path(op, params)?, query))
}

pub(crate) fn session_list_path(
    request: &medousa_types::SessionHistoryListRequest,
) -> Result<String, crate::SdkError> {
    let mut query = Vec::new();
    if let Some(limit) = request.limit {
        query.push(("limit", limit.to_string()));
    }
    if let Some(include) = request.include_sidebar {
        query.push(("include_sidebar", include.to_string()));
    }
    if let Some(include) = request.include_verification {
        query.push(("include_verification", include.to_string()));
    }
    if let Some(q) = &request.q {
        query.push(("q", q.clone()));
    }
    if let Some(cursor) = &request.cursor {
        query.push(("cursor", cursor.clone()));
    }
    op_path_query(&crate::generated::ops::SESSIONS_GET, &[], &query)
}
