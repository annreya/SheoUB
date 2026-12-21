//! Security state shared by the dispatcher (`tsec` rules, security groups).
//!
//! Everything is stored in the per-account [`Store`] under `security.*` keys:
//! * `security.tsec_user` — temporary rules for users (`Vec<TRule>`);
//! * `security.tsec_chat` — temporary rules for chats (`Vec<TRule>`);
//! * `security.sgroups` — security groups (`map name -> SGroup`);
//! * `security.allow_inline_query` — whether inline queries are allowed.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use hetor_core::Store;

pub const KEY_TSEC_USER: &str = "security.tsec_user";
pub const KEY_TSEC_CHAT: &str = "security.tsec_chat";
pub const KEY_SGROUPS: &str = "security.sgroups";
pub const KEY_ALLOW_INLINE_QUERY: &str = "security.allow_inline_query";

/// A single rule: `rule_type` is either `command` or `module`, `rule` is the name.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rule {
    pub rule_type: String,
    pub rule: String,
    /// Unix timestamp when the rule expires; `0` means forever.
    #[serde(default)]
    pub expires: i64,
}

impl Rule {
    pub fn is_active(&self, now: i64) -> bool {
        self.expires == 0 || self.expires > now
    }

    pub fn matches(&self, command: &str, module: &str) -> bool {
        match self.rule_type.as_str() {
            "command" => self.rule == command,
            "module" => self.rule == module,
            _ => false,
        }
    }
}

/// A rule bound to a target (user id or chat id).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TRule {
    pub target: i64,
    #[serde(flatten)]
    pub rule: Rule,
}

/// A security group: a named set of users with shared rules.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SGroup {
    #[serde(default)]
    pub users: Vec<i64>,
    #[serde(default)]
    pub rules: Vec<Rule>,
}

pub fn now_ts() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn load_tsec_users(store: &Store) -> Vec<TRule> {
    store.get(KEY_TSEC_USER).unwrap_or_default()
}

pub fn load_tsec_chats(store: &Store) -> Vec<TRule> {
    store.get(KEY_TSEC_CHAT).unwrap_or_default()
}

pub fn load_sgroups(store: &Store) -> BTreeMap<String, SGroup> {
    store.get(KEY_SGROUPS).unwrap_or_default()
}

/// Drops expired rules from a list, returning `true` when something was removed.
pub fn prune_expired(rules: &mut Vec<TRule>, now: i64) -> bool {
    let before = rules.len();
    rules.retain(|entry| entry.rule.is_active(now));
    rules.len() != before
}

/// Returns `true` when a `tsec` rule forbids `command`/`module` for this sender or chat.
///
/// Checks user rules, chat rules and the rules of every security group the sender belongs to.
pub fn is_denied(store: &Store, sender_id: i64, chat_id: i64, command: &str, module: &str) -> bool {
    let now = now_ts();
    for entry in load_tsec_users(store) {
        if entry.target == sender_id && entry.rule.is_active(now) && entry.rule.matches(command, module) {
            return true;
        }
    }
    for entry in load_tsec_chats(store) {
        if entry.target == chat_id && entry.rule.is_active(now) && entry.rule.matches(command, module) {
            return true;
        }
    }
    for group in load_sgroups(store).values() {
        if group.users.contains(&sender_id)
            && group
                .rules
                .iter()
                .any(|rule| rule.is_active(now) && rule.matches(command, module))
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        let path = std::env::temp_dir().join(format!("hetor-sec-{}.json", rand::random::<u64>()));
        Store::load(path)
    }

    #[test]
    fn user_rule_blocks_only_target_and_command() {
        let mut s = store();
        let rule = TRule {
            target: 42,
            rule: Rule {
                rule_type: "command".into(),
                rule: "ping".into(),
                expires: 0,
            },
        };
        s.set(KEY_TSEC_USER, &vec![rule]).unwrap();
        assert!(is_denied(&s, 42, 1, "ping", "ping"));
        assert!(!is_denied(&s, 42, 1, "help", "help"));
        assert!(!is_denied(&s, 43, 1, "ping", "ping"));
    }

    #[test]
    fn expired_rule_is_ignored() {
        let mut s = store();
        let rule = TRule {
            target: 42,
            rule: Rule {
                rule_type: "module".into(),
                rule: "calc".into(),
                expires: now_ts() - 10,
            },
        };
        s.set(KEY_TSEC_CHAT, &vec![rule]).unwrap();
        assert!(!is_denied(&s, 42, 1, "calc", "calc"));
    }

    #[test]
    fn sgroup_rule_applies_to_members() {
        let mut s = store();
        let mut groups = BTreeMap::new();
        groups.insert(
            "muted".to_string(),
            SGroup {
                users: vec![7],
                rules: vec![Rule {
                    rule_type: "command".into(),
                    rule: "ping".into(),
                    expires: 0,
                }],
            },
        );
        s.set(KEY_SGROUPS, &groups).unwrap();
        assert!(is_denied(&s, 7, 1, "ping", "ping"));
        assert!(!is_denied(&s, 8, 1, "ping", "ping"));
    }
}
