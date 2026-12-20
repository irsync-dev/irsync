//! Logged-in browsers: a random token in a cookie, kept in memory only,
//! so a restart logs everyone out.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// A session unused this long is gone.
pub const IDLE: Duration = Duration::from_secs(12 * 3600);

/// The most sessions kept; past it the least recently used goes.
const MAX: usize = 1000;

/// The cookie's name.
pub const COOKIE: &str = "irsync_session";

#[derive(Debug, Default)]
pub struct Sessions {
    last_use: HashMap<String, Instant>,
}

impl Sessions {
    /// A new session's token.
    pub fn open(&mut self, now: Instant) -> anyhow::Result<String> {
        self.last_use.retain(|_, t| now.duration_since(*t) < IDLE);
        if self.last_use.len() >= MAX {
            if let Some(oldest) = self
                .last_use
                .iter()
                .min_by_key(|(_, t)| **t)
                .map(|(k, _)| k.clone())
            {
                self.last_use.remove(&oldest);
            }
        }
        let mut buf = [0u8; 32];
        getrandom::fill(&mut buf).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
        let token = data_encoding::BASE64URL_NOPAD.encode(&buf);
        self.last_use.insert(token.clone(), now);
        Ok(token)
    }

    /// Whether `token` is a live session; counts as a use.
    pub fn touch(&mut self, token: &str, now: Instant) -> bool {
        match self.last_use.get_mut(token) {
            Some(t) if now.duration_since(*t) < IDLE => {
                *t = now;
                true
            }
            Some(_) => {
                self.last_use.remove(token);
                false
            }
            None => false,
        }
    }

    pub fn close(&mut self, token: &str) {
        self.last_use.remove(token);
    }
}

/// The `Set-Cookie` value that opens `token`'s session. `Secure` unless
/// the page is served over plain HTTP (on loopback, behind a proxy).
pub fn set_cookie(token: &str, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict{secure}")
}

/// The `Set-Cookie` value that ends the session in the browser.
pub fn clear_cookie(secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0{secure}")
}

/// The session token in a `Cookie` header's value, if there is one.
pub fn token_in(cookie_header: &str) -> Option<&str> {
    cookie_header
        .split(';')
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v)
        .filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_lives_while_it_is_used() {
        let mut s = Sessions::default();
        let t = Instant::now();
        let tok = s.open(t).unwrap();
        assert_eq!(tok.len(), 43);
        assert!(s.touch(&tok, t + IDLE / 2));
        assert!(s.touch(&tok, t + IDLE));
        assert!(!s.touch(&tok, t + IDLE * 3));
        assert!(!s.touch("nope", t));
        let tok = s.open(t).unwrap();
        s.close(&tok);
        assert!(!s.touch(&tok, t));
    }

    #[test]
    fn the_cookie_is_http_only_strict_and_secure_over_https() {
        let c = set_cookie("abc", true);
        assert_eq!(
            c,
            "irsync_session=abc; Path=/; HttpOnly; SameSite=Strict; Secure"
        );
        assert!(!set_cookie("abc", false).contains("Secure"));
        assert!(clear_cookie(true).contains("Max-Age=0"));
    }

    #[test]
    fn the_token_is_found_among_other_cookies() {
        assert_eq!(token_in("a=1; irsync_session=xyz; b=2"), Some("xyz"));
        assert_eq!(token_in("irsync_session="), None);
        assert_eq!(token_in("other=1"), None);
    }
}
