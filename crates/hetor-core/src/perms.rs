/// Who is allowed to run a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    /// Any user who can write to the chat.
    Everyone,
    /// The account owner and users explicitly listed as sudo.
    Sudo,
    /// Only the account owner (the logged-in account itself).
    Owner,
}

impl Permission {
    pub fn allows(self, sender_id: i64, owner_id: i64, sudo: &[i64]) -> bool {
        match self {
            Permission::Everyone => true,
            Permission::Sudo => sender_id == owner_id || sudo.contains(&sender_id),
            Permission::Owner => sender_id == owner_id,
        }
    }

    /// Like [`Self::allows`], but also treats extra owners (`owneradd`) as full owners.
    pub fn allows_with(self, sender_id: i64, owner_id: i64, owners: &[i64], sudo: &[i64]) -> bool {
        if sender_id == owner_id || owners.contains(&sender_id) {
            return true;
        }
        match self {
            Permission::Everyone => true,
            Permission::Sudo => sudo.contains(&sender_id),
            Permission::Owner => false,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Permission::Everyone => "everyone",
            Permission::Sudo => "sudo",
            Permission::Owner => "owner",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "everyone" | "all" => Some(Permission::Everyone),
            "sudo" => Some(Permission::Sudo),
            "owner" => Some(Permission::Owner),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_matrix() {
        assert!(Permission::Owner.allows(1, 1, &[]));
        assert!(!Permission::Owner.allows(2, 1, &[2]));
        assert!(Permission::Sudo.allows(2, 1, &[2]));
        assert!(!Permission::Sudo.allows(3, 1, &[2]));
        assert!(Permission::Everyone.allows(3, 1, &[]));
    }
}
