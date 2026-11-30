use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::error::AppResult;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub enum ToolRisk {
    ReadOnly,
    LowSideEffect,
    HighSideEffect,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub enum ApprovalDecision {
    Approve,
    Deny,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApprovalDecisionPayload {
    pub decision: ApprovalDecision,
    #[ts(type = "Record<string, unknown> | null")]
    pub edited_args: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub id: String,
    pub conversation_id: String,
    pub tool_name: String,
    pub args: Value,
    pub risk: ToolRisk,
    pub summary: String,
}

#[async_trait]
pub trait ApprovalGate: Send + Sync {
    async fn request_approval(&self, req: ApprovalRequest) -> AppResult<ApprovalDecisionPayload>;
}

/// Determines whether a tool invocation must wait for explicit user approval.
///
/// Safety invariants:
/// - `send_mail` and `os_delete_path` ALWAYS require approval.
/// - `ReadOnly` tools run without prompts.
/// - Once untrusted content (e.g. email bodies, webpages) has entered the turn (`tainted == true`),
///   ALL side-effecting tools require approval regardless of `auto_approve_low`.
pub fn requires_approval(
    tool_name: &str,
    risk: ToolRisk,
    auto_approve_low: bool,
    tainted: bool,
) -> bool {
    if tool_name == "send_mail" || tool_name == "os_delete_path" {
        return true;
    }
    match risk {
        ToolRisk::ReadOnly => false,
        ToolRisk::LowSideEffect => {
            if tainted {
                true
            } else {
                !auto_approve_low
            }
        }
        ToolRisk::HighSideEffect => true,
    }
}

/// Auto-approving test gate used in unit tests when testing non-interactive paths.
#[derive(Debug, Default)]
pub struct AlwaysApproveGate;

#[async_trait]
impl ApprovalGate for AlwaysApproveGate {
    async fn request_approval(&self, _req: ApprovalRequest) -> AppResult<ApprovalDecisionPayload> {
        Ok(ApprovalDecisionPayload {
            decision: ApprovalDecision::Approve,
            edited_args: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_matrix_enforces_safety_invariants() {
        assert!(!requires_approval("get_datetime", ToolRisk::ReadOnly, false, false));
        assert!(!requires_approval("get_datetime", ToolRisk::ReadOnly, false, true));

        assert!(requires_approval("write_note", ToolRisk::LowSideEffect, false, false));
        assert!(!requires_approval("write_note", ToolRisk::LowSideEffect, true, false));
        // Taint overrides auto-approve low risk
        assert!(requires_approval("write_note", ToolRisk::LowSideEffect, true, true));

        assert!(requires_approval("delete_event", ToolRisk::HighSideEffect, true, false));
        assert!(requires_approval("send_mail", ToolRisk::HighSideEffect, true, false));
        // Even if send_mail or os_delete_path were passed as LowSideEffect, they always require approval
        assert!(requires_approval("send_mail", ToolRisk::LowSideEffect, true, false));
        assert!(requires_approval("os_delete_path", ToolRisk::LowSideEffect, true, false));
    }
}
