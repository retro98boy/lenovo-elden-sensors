// SPDX-License-Identifier: GPL-3.0-or-later
use crate::config::{ChargeConfig, ChargeMode, SAFETY_MIN_PERCENT};
use crate::sysfs::{ChargeBehaviour, PowerSnapshot};

/// Evaluates the desired `charge_behaviour` given configuration, current power
/// supply readings, and whether bypass was active in the previous cycle.
pub fn evaluate(cfg: &ChargeConfig, snap: &PowerSnapshot, prev_bypass: bool) -> ChargeBehaviour {
    if !snap.adapter_online {
        return ChargeBehaviour::Auto;
    }
    let Some(cap) = snap.capacity else {
        return ChargeBehaviour::Auto;
    };
    if cap <= SAFETY_MIN_PERCENT {
        return ChargeBehaviour::Auto;
    }

    match cfg.mode {
        ChargeMode::Auto => ChargeBehaviour::Auto,
        ChargeMode::Hold => ChargeBehaviour::InhibitCharge,
        ChargeMode::Threshold => {
            if cap >= cfg.end_threshold {
                ChargeBehaviour::InhibitCharge
            } else if cap <= cfg.start_threshold {
                ChargeBehaviour::Auto
            } else if prev_bypass {
                ChargeBehaviour::InhibitCharge
            } else {
                ChargeBehaviour::Auto
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysfs::{PowerSupply, SysfsPowerSupply};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn snap(cap: Option<u8>, online: bool) -> PowerSnapshot {
        PowerSnapshot {
            capacity: cap,
            status: "Charging".to_string(),
            voltage_uv: Some(4_200_000),
            current_ua: Some(2_000_000),
            power_mw: Some(8_400),
            adapter_online: online,
            behaviour: Some(ChargeBehaviour::Auto),
        }
    }

    #[test]
    fn safety_floor_overrides_hold_and_threshold() {
        let hold = ChargeConfig {
            mode: ChargeMode::Hold,
            ..Default::default()
        };
        assert_eq!(
            evaluate(&hold, &snap(Some(20), true), true),
            ChargeBehaviour::Auto
        );
        assert_eq!(
            evaluate(&hold, &snap(Some(10), true), true),
            ChargeBehaviour::Auto
        );
        assert_eq!(
            evaluate(&hold, &snap(Some(21), true), false),
            ChargeBehaviour::InhibitCharge
        );
    }

    #[test]
    fn unplugged_or_missing_capacity_forces_auto() {
        let hold = ChargeConfig {
            mode: ChargeMode::Hold,
            ..Default::default()
        };
        assert_eq!(
            evaluate(&hold, &snap(Some(85), false), true),
            ChargeBehaviour::Auto
        );
        assert_eq!(
            evaluate(&hold, &snap(None, true), true),
            ChargeBehaviour::Auto
        );
    }

    #[test]
    fn threshold_hysteresis_transitions() {
        let cfg = ChargeConfig {
            mode: ChargeMode::Threshold,
            start_threshold: 70,
            end_threshold: 80,
        };
        // Rising toward end_threshold: stays Auto until 80
        assert_eq!(
            evaluate(&cfg, &snap(Some(75), true), false),
            ChargeBehaviour::Auto
        );
        assert_eq!(
            evaluate(&cfg, &snap(Some(80), true), false),
            ChargeBehaviour::InhibitCharge
        );
        // Dropping from 80: stays InhibitCharge in (70..80), switches to Auto at 70
        assert_eq!(
            evaluate(&cfg, &snap(Some(75), true), true),
            ChargeBehaviour::InhibitCharge
        );
        assert_eq!(
            evaluate(&cfg, &snap(Some(70), true), true),
            ChargeBehaviour::Auto
        );
    }

    #[test]
    fn config_validation_enforces_bounds() {
        assert!(ChargeConfig::default().validate().is_ok());
        assert!(ChargeConfig {
            mode: ChargeMode::Threshold,
            start_threshold: 20,
            end_threshold: 80,
        }
        .validate()
        .is_err());
        assert!(ChargeConfig {
            mode: ChargeMode::Threshold,
            start_threshold: 80,
            end_threshold: 80,
        }
        .validate()
        .is_err());
        assert!(ChargeConfig {
            mode: ChargeMode::Threshold,
            start_threshold: 80,
            end_threshold: 101,
        }
        .validate()
        .is_err());
    }

    #[test]
    fn sysfs_power_supply_ignores_wls_and_computes_power() {
        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("lenovo-elden-sysfs-test-{uniq}"));
        let bat = root.join("battery");
        let usb = root.join("qcom-battmgr-usb");
        let wls = root.join("qcom-battmgr-wls");
        fs::create_dir_all(&bat).unwrap();
        fs::create_dir_all(&usb).unwrap();
        fs::create_dir_all(&wls).unwrap();

        fs::write(bat.join("capacity"), "85\n").unwrap();
        fs::write(bat.join("status"), "Charging\n").unwrap();
        fs::write(bat.join("voltage_now"), "4422000\n").unwrap();
        fs::write(bat.join("current_now"), "3491000\n").unwrap();
        fs::write(bat.join("charge_behaviour"), "[auto] inhibit-charge\n").unwrap();
        fs::write(usb.join("online"), "0\n").unwrap();
        fs::write(usb.join("voltage_now"), "99000\n").unwrap();
        fs::write(wls.join("online"), "1\n").unwrap();

        let psy = SysfsPowerSupply::new(&root);
        let s = psy.read_snapshot().unwrap();
        assert_eq!(s.capacity, Some(85));
        assert_eq!(s.status, "Charging");
        assert!(!s.adapter_online);
        assert_eq!(s.behaviour, Some(ChargeBehaviour::Auto));
        assert_eq!(s.power_mw, Some(15_437));

        psy.set_behaviour(ChargeBehaviour::InhibitCharge).unwrap();
        assert_eq!(
            fs::read_to_string(bat.join("charge_behaviour")).unwrap(),
            "inhibit-charge\n"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
