use std::collections::BTreeSet;

use taut_format::SideEffectClass;

use crate::ScopedTool;

/// Runtime tool-execution policy enforcing side-effect denials and optional explicit tool allowlists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolPolicy {
    denied_side_effects: BTreeSet<u8>,
    allowed_tools: Option<BTreeSet<String>>,
}

impl ToolPolicy {
    /// Creates an unrestricted default runtime tool policy.
    pub fn new() -> Self {
        Self::default()
    }

    /// Denies execution of any tool carrying the given [`SideEffectClass`].
    pub fn deny_side_effect(&mut self, class: SideEffectClass) -> &mut Self {
        self.denied_side_effects.insert(class as u8);
        self
    }

    /// Returns `true` if the given [`SideEffectClass`] is denied by this policy.
    pub fn is_side_effect_denied(&self, class: SideEffectClass) -> bool {
        self.denied_side_effects.contains(&(class as u8))
    }

    /// Adds a tool name to the explicit allowlist. Once at least one tool is added,
    /// only tools present in the allowlist are permitted to execute.
    pub fn allow_tool(&mut self, tool_name: impl Into<String>) -> &mut Self {
        self.allowed_tools
            .get_or_insert_with(BTreeSet::new)
            .insert(tool_name.into());
        self
    }

    /// Returns `true` if neither side-effect denials nor an explicit allowlist are configured.
    pub fn is_unrestricted(&self) -> bool {
        self.denied_side_effects.is_empty() && self.allowed_tools.is_none()
    }

    /// Evaluates whether `tool` is permitted to execute under this policy.
    pub fn check(&self, tool: &ScopedTool) -> Result<(), String> {
        if self.is_side_effect_denied(tool.side_effect_class) {
            return Err(format!(
                "side-effect class '{}' is denied by runtime ToolPolicy",
                side_effect_name(tool.side_effect_class)
            ));
        }
        if let Some(ref allowlist) = self.allowed_tools {
            if !allowlist.contains(&tool.name) {
                return Err(format!(
                    "tool '{}' is not in runtime ToolPolicy allowlist",
                    tool.name
                ));
            }
        }
        Ok(())
    }
}

/// Parses a CLI/config side-effect class name (`read_only`, `idempotent_write`,
/// `state_mutating`, `external_irreversible`).
pub fn parse_side_effect_class(raw: &str) -> Result<SideEffectClass, String> {
    match raw.to_ascii_lowercase().as_str() {
        "read_only" | "readonly" => Ok(SideEffectClass::ReadOnly),
        "idempotent_write" | "idempotentwrite" => Ok(SideEffectClass::IdempotentWrite),
        "state_mutating" | "statemutating" => Ok(SideEffectClass::StateMutating),
        "external_irreversible" | "externalirreversible" => {
            Ok(SideEffectClass::ExternalIrreversible)
        }
        other => Err(format!(
            "invalid side-effect class '{other}' (expected read_only, idempotent_write, state_mutating, or external_irreversible)"
        )),
    }
}

/// Returns the canonical snake_case name for a [`SideEffectClass`].
pub const fn side_effect_name(class: SideEffectClass) -> &'static str {
    match class {
        SideEffectClass::ReadOnly => "read_only",
        SideEffectClass::IdempotentWrite => "idempotent_write",
        SideEffectClass::StateMutating => "state_mutating",
        SideEffectClass::ExternalIrreversible => "external_irreversible",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, class: SideEffectClass) -> ScopedTool {
        ScopedTool {
            tool_id: 1,
            name: name.to_string(),
            compact_schema: b"{}".to_vec(),
            side_effect_class: class,
        }
    }

    #[test]
    fn default_policy_allows_all_tools() {
        let policy = ToolPolicy::default();
        assert!(policy.is_unrestricted());
        assert!(policy
            .check(&tool(
                "submit_refund",
                SideEffectClass::ExternalIrreversible
            ))
            .is_ok());
    }

    #[test]
    fn policy_enforces_denied_side_effects_and_allowlist() {
        let mut policy = ToolPolicy::new();
        policy
            .deny_side_effect(SideEffectClass::ExternalIrreversible)
            .allow_tool("lookup_invoice");

        assert!(policy
            .check(&tool("lookup_invoice", SideEffectClass::ReadOnly))
            .is_ok());

        let err_class = policy
            .check(&tool(
                "submit_refund",
                SideEffectClass::ExternalIrreversible,
            ))
            .expect_err("denied side effect must fail");
        assert!(err_class.contains("external_irreversible"));

        let err_allow = policy
            .check(&tool("other_read", SideEffectClass::ReadOnly))
            .expect_err("non-allowlisted tool must fail");
        assert!(err_allow.contains("not in runtime ToolPolicy allowlist"));
    }
}
