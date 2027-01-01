use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Certificate and protocol policy for TLS connections.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TlsRigour {
    Lax,
    #[default]
    Normal,
    Strict,
}

impl TlsRigour {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lax => "lax",
            Self::Normal => "normal",
            Self::Strict => "strict",
        }
    }
}

impl FromStr for TlsRigour {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "lax" => Ok(Self::Lax),
            "normal" => Ok(Self::Normal),
            "strict" => Ok(Self::Strict),
            _ => Err(format!(
                "invalid tlsRigour value {:?}; expected lax, normal, or strict",
                value
            )),
        }
    }
}

impl fmt::Display for TlsRigour {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_rigour_parses_case_insensitively_and_defaults_to_normal() {
        assert_eq!(TlsRigour::default(), TlsRigour::Normal);
        assert_eq!("LAX".parse::<TlsRigour>().unwrap(), TlsRigour::Lax);
        assert_eq!("Normal".parse::<TlsRigour>().unwrap(), TlsRigour::Normal);
        assert_eq!("strict".parse::<TlsRigour>().unwrap(), TlsRigour::Strict);
        assert!("permissive".parse::<TlsRigour>().is_err());
    }
}
