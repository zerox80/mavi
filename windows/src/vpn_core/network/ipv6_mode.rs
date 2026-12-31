//! How a session treats IPv6, derived from the server's assignment.

use anyhow::Result;
use std::net::Ipv6Addr;

/// Local address for sessions without tunnel IPv6. It gives the split routes a
/// valid source on the adapter. Being link-local, it never matches the scope of
/// an internet destination, so Windows prefers IPv4 for dual-stack hosts.
const BLOCK_ADDRESS: Ipv6Addr = Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0x4d61, 0x7669);
const BLOCK_PREFIX_LEN: u8 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ipv6Mode {
    /// The server assigned an address and IPv6 travels through the tunnel.
    Tunnel { address: Ipv6Addr, prefix_len: u8 },
    /// The server is IPv4-only. IPv6 is still routed into the adapter, where the
    /// packet pump drops it, so it cannot leave through the physical network.
    Blocked,
}

impl Ipv6Mode {
    /// An IPv4-only server leaves every field empty. A partial assignment is
    /// malformed and refused before any networking is changed.
    pub fn from_assignment(
        address: Option<Ipv6Addr>,
        prefix_len: Option<u8>,
        gateway: Option<Ipv6Addr>,
    ) -> Result<Self> {
        match (address, prefix_len, gateway) {
            (None, None, None) => Ok(Self::Blocked),
            (Some(address), Some(prefix_len @ 0..=128), Some(_)) => Ok(Self::Tunnel {
                address,
                prefix_len,
            }),
            _ => anyhow::bail!(
                "IPV6_SETUP_FAILED: The server sent an incomplete IPv6 tunnel configuration. \
                 Connection refused to prevent IPv6 traffic bypassing the VPN."
            ),
        }
    }

    /// Address and prefix length to configure on the VPN adapter.
    pub const fn adapter_address(self) -> (Ipv6Addr, u8) {
        match self {
            Self::Tunnel {
                address,
                prefix_len,
            } => (address, prefix_len),
            Self::Blocked => (BLOCK_ADDRESS, BLOCK_PREFIX_LEN),
        }
    }

    pub const fn is_blocked(self) -> bool {
        matches!(self, Self::Blocked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vpn_core::reconnect::{compute_reconnect_delay, ReconnectDecision};
    use std::time::Duration;

    const ADDRESS: Ipv6Addr = Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 2);
    const GATEWAY: Ipv6Addr = Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 1);

    #[test]
    fn complete_assignment_is_tunneled() {
        let mode = Ipv6Mode::from_assignment(Some(ADDRESS), Some(64), Some(GATEWAY)).unwrap();
        assert!(!mode.is_blocked());
        assert_eq!(mode.adapter_address(), (ADDRESS, 64));
    }

    #[test]
    fn ipv4_only_server_blocks_ipv6_instead_of_failing() {
        let mode = Ipv6Mode::from_assignment(None, None, None).unwrap();
        assert!(mode.is_blocked());

        let (address, prefix_len) = mode.adapter_address();
        assert!(address.is_unicast_link_local());
        assert_eq!(prefix_len, 64);
    }

    #[test]
    fn partial_assignments_are_permanent_failures() {
        for present in 1..7u8 {
            let error = Ipv6Mode::from_assignment(
                (present & 1 != 0).then_some(ADDRESS),
                (present & 2 != 0).then_some(64),
                (present & 4 != 0).then_some(GATEWAY),
            )
            .unwrap_err();
            assert!(error.to_string().contains("prevent IPv6 traffic bypassing"));
            assert!(matches!(
                compute_reconnect_delay(Err(error), Duration::from_secs(1)),
                ReconnectDecision::PermanentFailure { .. }
            ));
        }
    }

    #[test]
    fn invalid_prefix_is_rejected() {
        assert!(Ipv6Mode::from_assignment(Some(ADDRESS), Some(129), Some(GATEWAY)).is_err());
    }
}
