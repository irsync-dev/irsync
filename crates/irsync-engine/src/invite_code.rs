//! The code of an invite (ADR-0059): what `irsync pair --code` takes. It
//! holds the daemon's id, a 16-byte secret and, only for a daemon that
//! runs without relays and discovery, its direct addresses. Written as
//! `irsync-` and base32 (no padding, lowercase) of a version byte and an
//! [`InviteCode`] message, about 90 characters. Read in either case, with
//! spaces and line breaks taken out, as a code copied from a mail or a
//! terminal may have them.

use data_encoding::BASE32_NOPAD;
use iroh::EndpointId;
use irsync_proto::v1::InviteCode;
use prost::Message;

/// What every code starts with.
pub const PREFIX: &str = "irsync-";

/// The code's layout: its first byte.
pub const VERSION: u8 = 1;

/// The secret's length in bytes (128 bits).
pub const SECRET_LEN: usize = 16;

/// The most addresses a code carries; a longer list is cut.
pub const MAX_ADDRESSES: usize = 8;

/// An invite's code, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    pub daemon: EndpointId,
    pub secret: [u8; SECRET_LEN],
    /// `HOST:PORT` each; empty unless the daemon is isolated.
    pub addresses: Vec<String>,
}

/// Why a text is no invite code. Each message says what to do.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CodeError {
    #[error("not an invite code: it must start with {PREFIX}")]
    NoPrefix,
    #[error("not an invite code: it is cut short or mistyped; copy it again")]
    Damaged,
    #[error("this invite code is from a newer irsync; update irsync on this machine")]
    NewerVersion,
}

impl Code {
    /// A new code for `daemon` with a fresh random secret.
    pub fn new(daemon: EndpointId, addresses: Vec<String>) -> Code {
        let mut secret = [0u8; SECRET_LEN];
        getrandom::fill(&mut secret).expect("the system's random source");
        Code {
            daemon,
            secret,
            addresses,
        }
    }

    /// The text to paste.
    pub fn encode(&self) -> String {
        let msg = InviteCode {
            daemon_id: self.daemon.as_bytes().to_vec(),
            secret: self.secret.to_vec(),
            addresses: self.addresses.iter().take(MAX_ADDRESSES).cloned().collect(),
        };
        let mut bytes = vec![VERSION];
        msg.encode(&mut bytes).expect("a Vec grows");
        format!(
            "{PREFIX}{}",
            BASE32_NOPAD.encode(&bytes).to_ascii_lowercase()
        )
    }

    /// The code in `text`.
    pub fn decode(text: &str) -> Result<Code, CodeError> {
        let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let lower = text.to_ascii_lowercase();
        let body = lower.strip_prefix(PREFIX).ok_or(CodeError::NoPrefix)?;
        let bytes = BASE32_NOPAD
            .decode(body.to_ascii_uppercase().as_bytes())
            .map_err(|_| CodeError::Damaged)?;
        match bytes.first() {
            Some(&VERSION) => {}
            Some(&v) if v > VERSION => return Err(CodeError::NewerVersion),
            _ => return Err(CodeError::Damaged),
        }
        let msg = InviteCode::decode(&bytes[1..]).map_err(|_| CodeError::Damaged)?;
        let id = <[u8; 32]>::try_from(msg.daemon_id.as_slice()).map_err(|_| CodeError::Damaged)?;
        let daemon = EndpointId::from_bytes(&id).map_err(|_| CodeError::Damaged)?;
        let secret =
            <[u8; SECRET_LEN]>::try_from(msg.secret.as_slice()).map_err(|_| CodeError::Damaged)?;
        if msg.addresses.len() > MAX_ADDRESSES {
            return Err(CodeError::Damaged);
        }
        Ok(Code {
            daemon,
            secret,
            addresses: msg.addresses,
        })
    }
}

/// The hash the daemon keeps of a secret.
pub fn secret_hash(secret: &[u8]) -> [u8; 32] {
    *blake3::keyed_hash(&HASH_KEY, secret).as_bytes()
}

/// Keys [`secret_hash`] to this use, so the hash is good for nothing else.
const HASH_KEY: [u8; 32] = *b"irsync invite secret hash v1 ...";

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> EndpointId {
        iroh::SecretKey::from_bytes(&[7; 32]).public()
    }

    #[test]
    fn a_code_reads_back_as_written() {
        for addresses in [vec![], vec!["192.168.1.5:4433".to_string()]] {
            let c = Code::new(id(), addresses);
            let text = c.encode();
            assert!(text.starts_with(PREFIX), "{text}");
            assert_eq!(text, text.to_ascii_lowercase());
            assert_eq!(Code::decode(&text).unwrap(), c);
        }
        let plain = Code::new(id(), vec![]).encode();
        assert!(plain.len() < 100, "{} characters: {plain}", plain.len());
    }

    #[test]
    fn a_pasted_code_may_be_upper_case_and_wrapped() {
        let c = Code::new(id(), vec![]);
        let text = c.encode();
        let (a, b) = text.split_at(30);
        let wrapped = format!("  {}\n  {} ", a.to_ascii_uppercase(), b);
        assert_eq!(Code::decode(&wrapped).unwrap(), c);
    }

    #[test]
    fn two_codes_never_share_a_secret() {
        assert_ne!(
            Code::new(id(), vec![]).secret,
            Code::new(id(), vec![]).secret
        );
    }

    #[test]
    fn damaged_codes_are_refused() {
        let text = Code::new(id(), vec![]).encode();
        assert_eq!(Code::decode("hello"), Err(CodeError::NoPrefix));
        assert_eq!(
            Code::decode(&text[..text.len() - 5]),
            Err(CodeError::Damaged)
        );
        assert_eq!(Code::decode(&format!("{text}!")), Err(CodeError::Damaged));
        assert_eq!(Code::decode(PREFIX), Err(CodeError::Damaged));
        let newer = format!(
            "{PREFIX}{}",
            BASE32_NOPAD.encode(&[VERSION + 1, 0]).to_ascii_lowercase()
        );
        assert_eq!(Code::decode(&newer), Err(CodeError::NewerVersion));
    }

    #[test]
    fn the_hash_is_keyed_and_fixed() {
        assert_eq!(secret_hash(b"a"), secret_hash(b"a"));
        assert_ne!(secret_hash(b"a"), secret_hash(b"b"));
        assert_ne!(secret_hash(b"a"), *blake3::hash(b"a").as_bytes());
    }
}
