//! Newtype ids, so the compiler stops us mixing them up.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Ties a [`Command`](crate::Command) to the [`Event`](crate::Event) that answers it.
///
/// The caller picks it (the UI counts up, a script can use any number). The core echoes it
/// back unchanged and never interprets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RequestId(pub u64);

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Lunfa's local name for one linked Signal account.
///
/// It is an opaque slot name chosen by Lunfa (for example `acc-1`). It is **never** the
/// phone number or the Signal ACI, so it is safe to log.
///
/// Valid ids are 1 to 64 characters of `a-z`, `0-9` and `-`.
///
/// ```
/// use lunfa_core::AccountId;
///
/// let id = AccountId::try_from("acc-1")?;
/// assert_eq!(id.as_str(), "acc-1");
/// assert!(AccountId::try_from("+31 6 1234 5678").is_err());
/// # Ok::<(), lunfa_core::InvalidAccountId>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AccountId(String);

/// The longest [`AccountId`] accepted.
pub const ACCOUNT_ID_MAX_LEN: usize = 64;

/// Why a string is not a valid [`AccountId`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("account id must be 1 to {ACCOUNT_ID_MAX_LEN} characters of a-z, 0-9 and '-'")]
pub struct InvalidAccountId;

impl AccountId {
    /// The id as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// For ids written in Lunfa's own source (demo data, examples). A test checks every
    /// such constant; a bad one trips the debug assertion.
    pub(crate) fn new_unchecked(value: &str) -> Self {
        debug_assert!(
            Self::try_from(value).is_ok(),
            "bad built-in account id {value:?}"
        );
        Self(value.to_owned())
    }
}

impl TryFrom<&str> for AccountId {
    type Error = InvalidAccountId;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        let valid_char = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        if value.is_empty() || value.len() > ACCOUNT_ID_MAX_LEN || !value.chars().all(valid_char) {
            return Err(InvalidAccountId);
        }
        Ok(Self(value.to_owned()))
    }
}

impl TryFrom<String> for AccountId {
    type Error = InvalidAccountId;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_from(value.as_str())
    }
}

impl From<AccountId> for String {
    fn from(id: AccountId) -> Self {
        id.0
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_id_accepts_slot_names() {
        for ok in ["a", "acc-1", "work-2", &"a".repeat(ACCOUNT_ID_MAX_LEN)] {
            assert!(AccountId::try_from(ok).is_ok(), "{ok:?} should be valid");
        }
    }

    #[test]
    fn account_id_rejects_everything_else() {
        let too_long = "a".repeat(ACCOUNT_ID_MAX_LEN + 1);
        for bad in [
            "",
            "Acc",
            "acc 1",
            "+31612345678",
            "acc_1",
            "ñ",
            too_long.as_str(),
        ] {
            assert_eq!(AccountId::try_from(bad), Err(InvalidAccountId), "{bad:?}");
        }
    }

    #[test]
    fn account_id_validates_when_deserialised() {
        assert!(serde_json::from_str::<AccountId>(r#""acc-1""#).is_ok());
        assert!(serde_json::from_str::<AccountId>(r#""+316""#).is_err());
    }
}
