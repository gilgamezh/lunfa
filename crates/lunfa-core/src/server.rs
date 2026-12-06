//! Which Signal servers Lunfa talks to.
//!
//! Signal runs a staging environment with its own accounts and data, separate from
//! production. Debug builds default to staging, so day-to-day development never touches a
//! real account; release builds default to production (`SPEC.md`, "Servers").

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use strum::{EnumIter, IntoStaticStr};

/// A Signal environment.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, IntoStaticStr, EnumIter,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Server {
    /// Signal's staging servers: test accounts only, nothing real.
    Staging,
    /// Signal's production servers: real accounts and real people.
    Production,
}

impl Server {
    /// The default for this build: [`Server::Staging`] in debug builds,
    /// [`Server::Production`] in release builds.
    #[must_use]
    pub const fn default_for_build() -> Self {
        Self::for_profile(cfg!(debug_assertions))
    }

    /// The default for a debug (`true`) or release (`false`) build.
    #[must_use]
    pub const fn for_profile(debug: bool) -> Self {
        if debug {
            Self::Staging
        } else {
            Self::Production
        }
    }

    /// The snake-case name, as used on the wire, in paths and on the command line.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

impl fmt::Display for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Text that is not `staging` or `production`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown server {0:?}: expected \"staging\" or \"production\"")]
pub struct UnknownServer(pub String);

impl FromStr for Server {
    type Err = UnknownServer;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "staging" => Ok(Self::Staging),
            "production" => Ok(Self::Production),
            other => Err(UnknownServer(other.to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strum::IntoEnumIterator;

    #[test]
    fn debug_builds_default_to_staging_and_release_builds_to_production() {
        assert_eq!(Server::for_profile(true), Server::Staging);
        assert_eq!(Server::for_profile(false), Server::Production);
    }

    #[test]
    fn this_build_uses_its_profile_default() {
        assert_eq!(
            Server::default_for_build(),
            Server::for_profile(cfg!(debug_assertions))
        );
    }

    #[test]
    fn names_round_trip_everywhere() {
        for server in Server::iter() {
            assert_eq!(server.as_str().parse::<Server>(), Ok(server));
            let json = serde_json::to_string(&server).unwrap();
            assert_eq!(json, format!("\"{server}\""));
        }
        assert!("Staging".parse::<Server>().is_err());
        assert!("prod".parse::<Server>().is_err());
    }
}
