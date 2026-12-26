use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::RuntimeError;

/// Typed value stored in a deterministic runtime state register.
#[derive(Debug, Clone, PartialEq)]
pub enum RegisterValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    List(Vec<RegisterValue>),
    Map(BTreeMap<String, RegisterValue>),
}

impl RegisterValue {
    /// Returns the static type name for diagnostics and formatting.
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Text(_) => "text",
            Self::List(_) => "list",
            Self::Map(_) => "map",
        }
    }

    /// Returns the underlying string if this value is [`RegisterValue::Text`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value.as_str()),
            _ => None,
        }
    }

    /// Returns the underlying integer if this value is [`RegisterValue::Int`].
    pub const fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    /// Returns the underlying boolean if this value is [`RegisterValue::Bool`].
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// Returns the underlying float if this value is [`RegisterValue::Float`].
    pub const fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(value) => Some(*value),
            _ => None,
        }
    }
}

impl From<bool> for RegisterValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for RegisterValue {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<f64> for RegisterValue {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl From<&str> for RegisterValue {
    fn from(value: &str) -> Self {
        Self::Text(value.to_string())
    }
}

impl From<String> for RegisterValue {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl fmt::Display for RegisterValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => write!(f, "null"),
            Self::Bool(v) => write!(f, "{v}"),
            Self::Int(v) => write!(f, "{v}"),
            Self::Float(v) => write!(f, "{v}"),
            Self::Text(v) => write!(f, "{v}"),
            Self::List(items) => {
                write!(f, "[")?;
                for (idx, item) in items.iter().enumerate() {
                    if idx > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{item}")?;
                }
                write!(f, "]")
            }
            Self::Map(entries) => {
                write!(f, "{{")?;
                for (idx, (key, val)) in entries.iter().enumerate() {
                    if idx > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{key}: {val}")?;
                }
                write!(f, "}}")
            }
        }
    }
}

/// Deterministic, ordered store of typed state registers carried across graph transitions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RegisterStore {
    values: BTreeMap<String, RegisterValue>,
}

impl RegisterStore {
    /// Creates an empty register store.
    pub fn new() -> Self {
        Self {
            values: BTreeMap::new(),
        }
    }

    /// Reads a register by name.
    pub fn get(&self, name: &str) -> Option<&RegisterValue> {
        self.values.get(name)
    }

    /// Inserts or updates a register value.
    pub fn set(
        &mut self,
        name: impl Into<String>,
        value: impl Into<RegisterValue>,
    ) -> Option<RegisterValue> {
        self.values.insert(name.into(), value.into())
    }

    /// Removes a register by name.
    pub fn remove(&mut self, name: &str) -> Option<RegisterValue> {
        self.values.remove(name)
    }

    /// Returns `true` if the register exists.
    pub fn contains(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }

    /// Returns the number of stored registers.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Returns `true` when no registers are populated.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Iterates over all stored registers in deterministic key order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &RegisterValue)> {
        self.values.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// Projects only the registers explicitly declared in `declared_reads`.
    ///
    /// Undeclared registers are never exposed to a node's co-processor invocation.
    pub fn project(&self, declared_reads: &[String]) -> BTreeMap<String, RegisterValue> {
        let mut projected = BTreeMap::new();
        for name in declared_reads {
            if let Some(value) = self.values.get(name) {
                projected.insert(name.clone(), value.clone());
            }
        }
        projected
    }

    /// Validates that every written register is declared in `declared_writes`, then commits them.
    pub fn apply_declared_writes(
        &mut self,
        node_id: u32,
        declared_writes: &[String],
        writes: BTreeMap<String, RegisterValue>,
    ) -> Result<Vec<String>, RuntimeError> {
        let allowed: BTreeSet<&str> = declared_writes.iter().map(String::as_str).collect();
        for key in writes.keys() {
            if !allowed.contains(key.as_str()) {
                return Err(RuntimeError::UndeclaredRegisterWrite {
                    node_id,
                    register: key.clone(),
                });
            }
        }

        let mut updated = Vec::with_capacity(writes.len());
        for (key, value) in writes {
            updated.push(key.clone());
            self.values.insert(key, value);
        }
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_exposes_only_declared_reads() {
        let mut store = RegisterStore::new();
        store.set("ticket_id", "INC-42");
        store.set("secret_raw_dump", "huge raw output");
        store.set("severity", 2_i64);

        let reads = vec!["ticket_id".to_string(), "missing".to_string()];
        let projected = store.project(&reads);

        assert_eq!(projected.len(), 1);
        assert_eq!(
            projected.get("ticket_id"),
            Some(&RegisterValue::Text("INC-42".to_string()))
        );
        assert!(!projected.contains_key("secret_raw_dump"));
        assert!(!projected.contains_key("severity"));
    }

    #[test]
    fn apply_declared_writes_rejects_undeclared_registers() {
        let mut store = RegisterStore::new();
        let declared = vec!["summary".to_string()];

        let mut bad_writes = BTreeMap::new();
        bad_writes.insert("summary".to_string(), RegisterValue::from("ok"));
        bad_writes.insert("unauthorized".to_string(), RegisterValue::from(true));

        let err = store
            .apply_declared_writes(7, &declared, bad_writes)
            .expect_err("undeclared register write must fail");
        assert_eq!(
            err,
            RuntimeError::UndeclaredRegisterWrite {
                node_id: 7,
                register: "unauthorized".to_string(),
            }
        );
        assert!(store.is_empty(), "failed write batch must remain atomic");

        let mut good_writes = BTreeMap::new();
        good_writes.insert("summary".to_string(), RegisterValue::from("resolved"));
        let updated = store
            .apply_declared_writes(7, &declared, good_writes)
            .expect("declared write should succeed");
        assert_eq!(updated, vec!["summary".to_string()]);
        assert_eq!(
            store.get("summary").and_then(RegisterValue::as_str),
            Some("resolved")
        );
    }
}
