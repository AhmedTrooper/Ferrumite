// Inside /crates/ferrum-core/src/host/enforcer.rs

use ferrum_ipc_protocol::messages::MessageHeader;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// High-performance capability verification matrix sitting securely inside the Main process boundary.
pub struct CentralizedCapabilityEnforcer {
    // Maps active cryptographic plugin tokens directly to their authorized capability bitmasks
    token_permission_matrix: Arc<RwLock<HashMap<u64, u64>>>,
}

impl CentralizedCapabilityEnforcer {
    /// Instantiates a brand-new, isolated authorization coordinator.
    pub fn new() -> Self {
        Self {
            token_permission_matrix: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Registers a newly initialized, cryptographically signed plugin token with its approved manifest permissions.
    pub async fn register_plugin_token(
        &self,
        validation_token: u64,
        assigned_capabilities_mask: u64,
    ) {
        let mut matrix = self.token_permission_matrix.write().await;
        matrix.insert(validation_token, assigned_capabilities_mask);
    }

    /// Revokes an authorization token instantly if a plugin crashes or is purged from memory.
    pub async fn revoke_plugin_token(&self, validation_token: u64) {
        let mut matrix = self.token_permission_matrix.write().await;
        matrix.remove(&validation_token);
    }

    /// Strictly scrutinizes an incoming packet header against our runtime capability matrix mapping.
    /// This is the primary gatekeeper blocking unauthorized privilege escalation attempts.
    pub async fn verify_action_privilege(
        &self,
        header: &MessageHeader,
        required_capability_bit: u64,
    ) -> bool {
        let matrix = self.token_permission_matrix.read().await;

        // 1. Locate the token provided in the zero-copy packet header
        let allowed_mask = match matrix.get(&header.token) {
            Some(mask) => *mask,
            None => return false, // Token completely unrecognized or expired -> Instant Reject
        };

        // 2. Execute a bitwise AND pass to confirm the exact permission bit is enabled
        (allowed_mask & required_capability_bit) == required_capability_bit
    }
}

impl Default for CentralizedCapabilityEnforcer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_ipc_protocol::messages::MessageType;

    #[tokio::test]
    async fn test_strict_capability_authorization_matrix_filtering() {
        let enforcer = CentralizedCapabilityEnforcer::new();

        let secure_token = 0xDEADC0DE90abcdef;
        let mock_fs_read_bit = 1 << 0;
        let mock_network_bit = 1 << 2;

        // Register a plugin that only has authorized access to File System Read
        enforcer
            .register_plugin_token(secure_token, mock_fs_read_bit)
            .await;

        // Construct an incoming packet tracking a mock command request
        let valid_header = MessageHeader::new(MessageType::InvokeCommand, 1, 42, secure_token, 512);

        // 1. Confirm that approved capability checks succeed cleanly
        let fs_check = enforcer
            .verify_action_privilege(&valid_header, mock_fs_read_bit)
            .await;
        assert!(fs_check);

        // 2. Confirm that unassigned capabilities are explicitly blocked from executing
        let network_check = enforcer
            .verify_action_privilege(&valid_header, mock_network_bit)
            .await;
        assert!(!network_check);

        // 3. Confirm that requests packing an completely fabricated or fake token fail instantly
        let bad_header = MessageHeader::new(
            MessageType::InvokeCommand,
            2,
            42,
            0xFAFEFAFEFAFEFAFE, // Forged token value
            512,
        );
        let forgery_check = enforcer
            .verify_action_privilege(&bad_header, mock_fs_read_bit)
            .await;
        assert!(!forgery_check);
    }
}
