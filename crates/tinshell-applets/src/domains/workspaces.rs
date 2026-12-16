//! workspaces applet backend domain.

use serde_json::Value;
use tinshell_ipc::applets::AppletError;

use super::{Domain, pending, unknown};

pub struct WorkspacesDomain;

impl Domain for WorkspacesDomain {
    fn name(&self) -> &'static str {
        "workspaces"
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "fetchWorkspaceState",
            "jumpToWorkspace",
            "onWorkspaceEvents",
        ]
    }

    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("workspaces", member);
        }
        pending(&format!("workspaces.{member}"))
    }
}
