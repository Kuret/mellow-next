//! The operating system's light or dark preference for web pages. It never
//! describes Mellow's own look, which people can choose separately.
use serde::{Deserialize, Serialize};

/// The shell passes the current value to every helper in this variable.
/// People can set the same variable to override the operating system.
pub const COLOR_SCHEME: &str = "MELLOW_COLOR_SCHEME";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum ColorScheme {
    /// Also stands for no preference, as it does in CSS.
    #[default]
    Light,
    Dark,
}

impl ColorScheme {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn from_env() -> Option<Self> {
        Self::parse(&std::env::var(COLOR_SCHEME).ok()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Control, ProfileCommand};

    #[test]
    fn a_change_round_trips_on_both_channels() -> anyhow::Result<()> {
        for (scheme, name) in [(ColorScheme::Light, "Light"), (ColorScheme::Dark, "Dark")] {
            assert_eq!(ColorScheme::parse(scheme.name()), Some(scheme));
            // The Gecko helper reads this JSON without the Rust types.
            let wire = format!("{{\"ColorScheme\":\"{name}\"}}\n");
            let mut bytes = vec![];
            Control::ColorScheme(scheme).write(&mut bytes)?;
            assert_eq!(bytes, wire.as_bytes());
            assert_eq!(
                Control::read(&mut bytes.as_slice())?,
                Control::ColorScheme(scheme)
            );
            bytes.clear();
            ProfileCommand::ColorScheme(scheme).write(&mut bytes)?;
            assert_eq!(bytes, wire.as_bytes());
            assert_eq!(
                ProfileCommand::read(&mut bytes.as_slice())?,
                ProfileCommand::ColorScheme(scheme)
            );
        }
        for value in ["", "Dark", "auto", "dark "] {
            assert!(ColorScheme::parse(value).is_none());
        }
        assert!(Control::read(&mut &b"{\"ColorScheme\":\"Sepia\"}\n"[..]).is_err());
        Ok(())
    }
}
