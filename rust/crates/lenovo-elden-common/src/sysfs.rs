// SPDX-License-Identifier: GPL-3.0-or-later
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const DEFAULT_SYSFS_ROOT: &str = "/sys/class/power_supply";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeBehaviour {
    Auto,
    InhibitCharge,
}

impl ChargeBehaviour {
    pub fn as_str(self) -> &'static str {
        match self {
            ChargeBehaviour::Auto => "auto",
            ChargeBehaviour::InhibitCharge => "inhibit-charge",
        }
    }

    /// Parses sysfs `charge_behaviour` strings such as `[auto] inhibit-charge`
    /// or `auto [inhibit-charge]`, as well as plain `auto` / `inhibit-charge`.
    pub fn parse_sysfs(raw: &str) -> Option<Self> {
        for token in raw.split_whitespace() {
            if let Some(inner) = token.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
                return Self::from_token(inner);
            }
        }
        Self::from_token(raw.trim())
    }

    fn from_token(tok: &str) -> Option<Self> {
        match tok {
            "auto" => Some(ChargeBehaviour::Auto),
            "inhibit-charge" => Some(ChargeBehaviour::InhibitCharge),
            _ => None,
        }
    }
}

impl fmt::Display for ChargeBehaviour {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerSnapshot {
    pub capacity: Option<u8>,
    pub status: String,
    pub voltage_uv: Option<i64>,
    pub current_ua: Option<i64>,
    pub power_mw: Option<i64>,
    pub adapter_online: bool,
    pub behaviour: Option<ChargeBehaviour>,
}

impl Default for PowerSnapshot {
    fn default() -> Self {
        Self {
            capacity: None,
            status: "Unknown".to_string(),
            voltage_uv: None,
            current_ua: None,
            power_mw: None,
            adapter_online: false,
            behaviour: None,
        }
    }
}

pub trait PowerSupply {
    fn read_snapshot(&self) -> io::Result<PowerSnapshot>;
    fn set_behaviour(&self, behaviour: ChargeBehaviour) -> io::Result<()>;
}

#[derive(Debug, Clone)]
pub struct SysfsPowerSupply {
    root: PathBuf,
}

impl Default for SysfsPowerSupply {
    fn default() -> Self {
        Self::new(DEFAULT_SYSFS_ROOT)
    }
}

impl SysfsPowerSupply {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn battery_dir(&self) -> PathBuf {
        self.root.join("battery")
    }

    fn read_trimmed(path: &Path) -> io::Result<String> {
        Ok(fs::read_to_string(path)?.trim().to_string())
    }

    fn read_opt_i64(path: &Path) -> Option<i64> {
        Self::read_trimmed(path).ok()?.parse::<i64>().ok()
    }

    /// Reads adapter online from `qcom-battmgr-usb/online`, falling back to any
    /// `ucsi-source-psy-*/online == 1`. Explicitly ignores `qcom-battmgr-wls`
    /// because it falsely reports `online=1` on Lenovo Y700 Gen4.
    fn read_adapter_online(&self) -> bool {
        let usb_online = self.root.join("qcom-battmgr-usb/online");
        if let Some(val) = Self::read_opt_i64(&usb_online) {
            return val == 1;
        }
        let Ok(entries) = fs::read_dir(&self.root) else {
            return false;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if name_str.starts_with("ucsi-source-psy-")
                && Self::read_opt_i64(&entry.path().join("online")) == Some(1)
            {
                return true;
            }
        }
        false
    }
}

impl PowerSupply for SysfsPowerSupply {
    fn read_snapshot(&self) -> io::Result<PowerSnapshot> {
        let bat = self.battery_dir();
        let capacity = Self::read_opt_i64(&bat.join("capacity"))
            .and_then(|v| u8::try_from(v.clamp(0, 100)).ok());
        let status = Self::read_trimmed(&bat.join("status"))?;
        let voltage_uv = Self::read_opt_i64(&bat.join("voltage_now"));
        let current_ua = Self::read_opt_i64(&bat.join("current_now"));
        // Compute power from battery/voltage_now * battery/current_now;
        // qcom-battmgr-usb/voltage_now is bogus (~99 mV) on this hardware.
        let power_mw = match (voltage_uv, current_ua) {
            (Some(v), Some(i)) => {
                let mw = (i128::from(v) * i128::from(i)) / 1_000_000_000;
                i64::try_from(mw).ok()
            }
            _ => None,
        };
        let behaviour = Self::read_trimmed(&bat.join("charge_behaviour"))
            .ok()
            .and_then(|s| ChargeBehaviour::parse_sysfs(&s));
        let adapter_online = self.read_adapter_online();
        Ok(PowerSnapshot {
            capacity,
            status,
            voltage_uv,
            current_ua,
            power_mw,
            adapter_online,
            behaviour,
        })
    }

    fn set_behaviour(&self, behaviour: ChargeBehaviour) -> io::Result<()> {
        fs::write(
            self.battery_dir().join("charge_behaviour"),
            format!("{}\n", behaviour.as_str()),
        )
    }
}
