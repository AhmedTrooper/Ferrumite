use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Permission {
    FsRead,
    FsWrite,
    NetworkHttp,
    WindowManagement,
}

pub struct PermissionManager {
    granted: HashSet<Permission>,
}

impl PermissionManager {
    pub fn new() -> Self {
        Self {
            granted: HashSet::new(),
        }
    }

    pub fn grant(&mut self, permission: Permission) {
        self.granted.insert(permission);
    }

    pub fn revoke(&mut self, permission: Permission) {
        self.granted.remove(&permission);
    }

    pub fn has_permission(&self, permission: &Permission) -> bool {
        self.granted.contains(permission)
    }
}

impl Default for PermissionManager {
    fn default() -> Self {
        Self::new()
    }
}
