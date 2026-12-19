//! Permission tiers → decisions (master plan §13).

use std::collections::HashSet;

use neo_core::Tier;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Run without asking (tiers 0-1, or a tier-2 scope already approved).
    Allow,
    /// Ask the user; a "yes" is remembered for this scope.
    AskOnce,
    /// Ask every time (tier 3, or anything triggered while handling untrusted content).
    Confirm,
    /// Never (tier 4).
    Deny,
}

#[derive(Debug, Default, Clone)]
pub struct PermissionPolicy {
    approved_scopes: HashSet<String>,
    /// Tools the user has blacklisted; treated as tier 4.
    blocked: HashSet<String>,
}

impl PermissionPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    /// `scope` identifies what a tier-2 approval covers, e.g. `files.read:~/Documents`.
    /// `untrusted_context`: this turn has read web/email/document content, so a prompt
    /// injection could be steering the call; anything beyond read-only needs a human.
    pub fn decide(&self, tool: &str, tier: Tier, scope: &str, untrusted_context: bool) -> Decision {
        if self.blocked.contains(tool) {
            return Decision::Deny;
        }
        match tier {
            Tier::Forbidden => Decision::Deny,
            Tier::Destructive => Decision::Confirm,
            _ if untrusted_context && tier > Tier::Benign => Decision::Confirm,
            Tier::Sensitive if self.approved_scopes.contains(scope) => Decision::Allow,
            Tier::Sensitive => Decision::AskOnce,
            Tier::Benign | Tier::Reversible => Decision::Allow,
        }
    }

    pub fn remember_approval(&mut self, scope: impl Into<String>) {
        self.approved_scopes.insert(scope.into());
    }

    pub fn revoke_all(&mut self) {
        self.approved_scopes.clear();
    }

    pub fn block_tool(&mut self, tool: impl Into<String>) {
        self.blocked.insert(tool.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_map_to_policy() {
        let p = PermissionPolicy::new();
        assert_eq!(
            p.decide("time.now", Tier::Benign, "", false),
            Decision::Allow
        );
        assert_eq!(
            p.decide("apps.open", Tier::Reversible, "", false),
            Decision::Allow
        );
        assert_eq!(
            p.decide("files.read", Tier::Sensitive, "docs", false),
            Decision::AskOnce
        );
        assert_eq!(
            p.decide("files.move", Tier::Destructive, "", false),
            Decision::Confirm
        );
        assert_eq!(
            p.decide("bank.pay", Tier::Forbidden, "", false),
            Decision::Deny
        );
    }

    #[test]
    fn ask_once_is_remembered_per_scope() {
        let mut p = PermissionPolicy::new();
        p.remember_approval("files.read:docs");
        assert_eq!(
            p.decide("files.read", Tier::Sensitive, "files.read:docs", false),
            Decision::Allow
        );
        assert_eq!(
            p.decide("files.read", Tier::Sensitive, "files.read:other", false),
            Decision::AskOnce
        );
        p.revoke_all();
        assert_eq!(
            p.decide("files.read", Tier::Sensitive, "files.read:docs", false),
            Decision::AskOnce
        );
    }

    #[test]
    fn destructive_never_remembered() {
        let mut p = PermissionPolicy::new();
        p.remember_approval("files.move:x");
        assert_eq!(
            p.decide("files.move", Tier::Destructive, "files.move:x", false),
            Decision::Confirm
        );
    }

    #[test]
    fn untrusted_context_escalates() {
        let mut p = PermissionPolicy::new();
        p.remember_approval("s");
        assert_eq!(p.decide("calc", Tier::Benign, "", true), Decision::Allow);
        assert_eq!(
            p.decide("apps.open", Tier::Reversible, "", true),
            Decision::Confirm
        );
        assert_eq!(
            p.decide("files.read", Tier::Sensitive, "s", true),
            Decision::Confirm
        );
    }

    #[test]
    fn blocked_tools_denied() {
        let mut p = PermissionPolicy::new();
        p.block_tool("apps.open");
        assert_eq!(
            p.decide("apps.open", Tier::Reversible, "", false),
            Decision::Deny
        );
    }
}
