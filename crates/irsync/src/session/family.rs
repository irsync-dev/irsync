//! Which kind of system each side of a session runs on. Both sides state
//! it in the handshake (`Hello.platform`, `HelloAck.platform`).

use irsync_proto::v1::PlatformFamily;

use crate::platform::Platform;

/// A peer that did not say what it runs on, or said something this build
/// does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnknownFamily;

/// The two sides of a session. Decisions about which metadata a session
/// applies or sends read `local` from here, not from `Platform::CURRENT`,
/// so a test can pretend to be the other platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Families {
    pub local: Platform,
    pub peer: Platform,
}

impl Families {
    /// The families of a session whose peer said `peer`. An unspecified or
    /// unknown value is an error: peers of the same protocol version
    /// always say.
    pub fn from_wire(local: Platform, peer: PlatformFamily) -> Result<Families, UnknownFamily> {
        let peer = match peer {
            PlatformFamily::Unix => Platform::Unix,
            PlatformFamily::Windows => Platform::Windows,
            PlatformFamily::Unspecified => return Err(UnknownFamily),
        };
        Ok(Families { local, peer })
    }

    /// Whether the two sides run on different kinds of system.
    pub fn mixed(self) -> bool {
        self.local != self.peer
    }
}

/// The platform a wire value names; `None` for an unspecified one.
pub fn platform_of(f: PlatformFamily) -> Option<Platform> {
    match f {
        PlatformFamily::Unix => Some(Platform::Unix),
        PlatformFamily::Windows => Some(Platform::Windows),
        PlatformFamily::Unspecified => None,
    }
}

/// What a side of kind `p` says on the wire.
pub fn wire(p: Platform) -> PlatformFamily {
    match p {
        Platform::Unix => PlatformFamily::Unix,
        Platform::Windows => PlatformFamily::Windows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absent_family_is_refused() {
        for local in [Platform::Unix, Platform::Windows] {
            assert_eq!(
                Families::from_wire(local, PlatformFamily::Unspecified),
                Err(UnknownFamily)
            );
        }
    }

    #[test]
    fn mixed_only_when_the_two_differ() {
        let f = |l, p| Families::from_wire(l, p).unwrap();
        assert!(!f(Platform::Unix, PlatformFamily::Unix).mixed());
        assert!(!f(Platform::Windows, PlatformFamily::Windows).mixed());
        assert!(f(Platform::Unix, PlatformFamily::Windows).mixed());
        assert!(f(Platform::Windows, PlatformFamily::Unix).mixed());
    }

    #[test]
    fn platform_of_inverts_wire() {
        for p in [Platform::Unix, Platform::Windows] {
            assert_eq!(platform_of(wire(p)), Some(p));
        }
        assert_eq!(platform_of(PlatformFamily::Unspecified), None);
    }

    #[test]
    fn the_wire_value_names_the_platform_back() {
        for p in [Platform::Unix, Platform::Windows] {
            assert_eq!(Families::from_wire(p, wire(p)).unwrap().peer, p);
        }
    }
}
