// SPDX-License-Identifier: GPL-3.0-or-later
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;
use std::str::FromStr;

/// Hardcoded safety floor: below or at this percentage, charging is always allowed.
pub const SAFETY_MIN_PERCENT: u8 = 20;
pub const DEFAULT_CONFIG_PATH: &str = "/etc/lenovo-elden-charge/config.toml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ChargeMode {
    #[default]
    Auto,
    Hold,
    Threshold,
}

impl fmt::Display for ChargeMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChargeMode::Auto => f.write_str("auto"),
            ChargeMode::Hold => f.write_str("hold"),
            ChargeMode::Threshold => f.write_str("threshold"),
        }
    }
}

impl FromStr for ChargeMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(ChargeMode::Auto),
            "hold" => Ok(ChargeMode::Hold),
            "threshold" => Ok(ChargeMode::Threshold),
            other => Err(format!("unknown charge mode: {other}")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChargeConfig {
    pub mode: ChargeMode,
    pub start_threshold: u8,
    pub end_threshold: u8,
}

impl Default for ChargeConfig {
    fn default() -> Self {
        Self {
            mode: ChargeMode::Auto,
            start_threshold: 70,
            end_threshold: 80,
        }
    }
}

impl ChargeConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.start_threshold <= SAFETY_MIN_PERCENT {
            return Err(format!(
                "start_threshold ({}) must be greater than safety floor ({SAFETY_MIN_PERCENT})",
                self.start_threshold
            ));
        }
        if self.start_threshold >= self.end_threshold {
            return Err(format!(
                "start_threshold ({}) must be less than end_threshold ({})",
                self.start_threshold, self.end_threshold
            ));
        }
        if self.end_threshold > 100 {
            return Err(format!(
                "end_threshold ({}) must be <= 100",
                self.end_threshold
            ));
        }
        Ok(())
    }

    pub fn load_or_default(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(raw) => {
                let cfg: Self =
                    toml::from_str(&raw).map_err(|e| format!("parse {}: {e}", path.display()))?;
                cfg.validate()?;
                Ok(cfg)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("read {}: {e}", path.display())),
        }
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("create dir {}: {e}", parent.display()))?;
            }
        }
        let body = toml::to_string_pretty(self).map_err(|e| format!("serialize config: {e}"))?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, body).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        if let Err(e) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("rename to {}: {e}", path.display()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn config_save_atomic_and_load_roundtrip() {
        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("lenovo-elden-cfg-test-{uniq}"));
        let path = dir.join("config.toml");

        assert_eq!(
            ChargeConfig::load_or_default(&path).unwrap(),
            ChargeConfig::default()
        );

        let custom = ChargeConfig {
            mode: ChargeMode::Threshold,
            start_threshold: 65,
            end_threshold: 85,
        };
        custom.save_atomic(&path).unwrap();
        assert_eq!(ChargeConfig::load_or_default(&path).unwrap(), custom);
        assert!(!path.with_extension("toml.tmp").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
