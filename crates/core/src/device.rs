//! Devices paired with a server.

use serde::{Deserialize, Serialize};

use crate::{DeviceId, Timestamp};

/// Operating system of a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Os {
    /// Linux, including SteamOS.
    Linux,
    /// Windows.
    Windows,
    /// Anything else. Not supported in v1, but readable so a newer client
    /// does not break an older one.
    #[serde(other)]
    Other,
}

impl Os {
    /// The operating system this program was built for.
    pub const fn current() -> Self {
        if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Other
        }
    }
}

/// A PC or Steam Deck paired with a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    /// This device's ID.
    pub id: DeviceId,
    /// Name the user gave it, such as `Living room Deck`.
    pub name: String,
    /// Its operating system.
    pub os: Os,
    /// When it was paired.
    pub paired_at: Timestamp,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_os_reads_as_other() {
        let os: Os = serde_json::from_str("\"macos\"").unwrap();
        assert_eq!(os, Os::Other);
    }

    #[test]
    fn current_os_is_known_on_supported_platforms() {
        if cfg!(any(target_os = "linux", windows)) {
            assert_ne!(Os::current(), Os::Other);
        }
    }
}
