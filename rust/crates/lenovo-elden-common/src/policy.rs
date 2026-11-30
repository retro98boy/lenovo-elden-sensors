// SPDX-License-Identifier: GPL-3.0-or-later
use crate::config::{ChargeConfig, ChargeMode, SAFETY_MIN_PERCENT};
use crate::sysfs::{ChargeBehaviour, PowerSnapshot};

/// Result of evaluating the charging policy for one cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PolicyDecision {
    pub behaviour: ChargeBehaviour,
    /// Whether `Threshold` mode is currently in an active charging cycle
    /// (started at or below `start_threshold` and charging up to `end_threshold`).
    pub threshold_charging: bool,
}

/// Evaluates the desired `charge_behaviour` given configuration, current power
/// supply readings, and whether `Threshold` mode was in an active charging cycle.
///
/// In `Threshold` mode, charging only starts when `capacity <= start_threshold`
/// (or at/below `SAFETY_MIN_PERCENT`) and continues until `capacity >= end_threshold`.
/// Plugging in or switching to `Threshold` while `start_threshold < capacity < end_threshold`
/// defaults to `InhibitCharge` (bypass) rather than starting a charge cycle.
pub fn evaluate(
    cfg: &ChargeConfig,
    snap: &PowerSnapshot,
    prev_threshold_charging: bool,
) -> PolicyDecision {
    if !snap.adapter_online {
        return PolicyDecision {
            behaviour: ChargeBehaviour::Auto,
            threshold_charging: false,
        };
    }
    let Some(cap) = snap.capacity else {
        return PolicyDecision {
            behaviour: ChargeBehaviour::Auto,
            threshold_charging: false,
        };
    };
    if cap <= SAFETY_MIN_PERCENT {
        return PolicyDecision {
            behaviour: ChargeBehaviour::Auto,
            threshold_charging: cfg.mode == ChargeMode::Threshold,
        };
    }

    match cfg.mode {
        ChargeMode::Auto => PolicyDecision {
            behaviour: ChargeBehaviour::Auto,
            threshold_charging: false,
        },
        ChargeMode::Hold => PolicyDecision {
            behaviour: ChargeBehaviour::InhibitCharge,
            threshold_charging: false,
        },
        ChargeMode::Threshold => {
            if cap <= cfg.start_threshold {
                PolicyDecision {
                    behaviour: ChargeBehaviour::Auto,
                    threshold_charging: true,
                }
            } else if cap >= cfg.end_threshold {
                PolicyDecision {
                    behaviour: ChargeBehaviour::InhibitCharge,
                    threshold_charging: false,
                }
            } else if prev_threshold_charging {
                PolicyDecision {
                    behaviour: ChargeBehaviour::Auto,
                    threshold_charging: true,
                }
            } else {
                PolicyDecision {
                    behaviour: ChargeBehaviour::InhibitCharge,
                    threshold_charging: false,
                }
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
            evaluate(&hold, &snap(Some(20), true), false).behaviour,
            ChargeBehaviour::Auto
        );
        assert_eq!(
            evaluate(&hold, &snap(Some(10), true), false).behaviour,
            ChargeBehaviour::Auto
        );
        assert_eq!(
            evaluate(&hold, &snap(Some(21), true), false).behaviour,
            ChargeBehaviour::InhibitCharge
        );

        // In Threshold mode, hitting the safety floor enters a charging cycle
        // so it charges smoothly up to end_threshold rather than stopping at 22%.
        let thresh = ChargeConfig {
            mode: ChargeMode::Threshold,
            start_threshold: 21,
            end_threshold: 80,
        };
        let d = evaluate(&thresh, &snap(Some(20), true), false);
        assert_eq!(d.behaviour, ChargeBehaviour::Auto);
        assert!(d.threshold_charging);
    }

    #[test]
    fn unplugged_or_missing_capacity_forces_auto() {
        let hold = ChargeConfig {
            mode: ChargeMode::Hold,
            ..Default::default()
        };
        assert_eq!(
            evaluate(&hold, &snap(Some(85), false), true),
            PolicyDecision {
                behaviour: ChargeBehaviour::Auto,
                threshold_charging: false,
            }
        );
        assert_eq!(
            evaluate(&hold, &snap(None, true), true),
            PolicyDecision {
                behaviour: ChargeBehaviour::Auto,
                threshold_charging: false,
            }
        );
    }

    #[test]
    fn threshold_hysteresis_transitions() {
        let cfg = ChargeConfig {
            mode: ChargeMode::Threshold,
            start_threshold: 21,
            end_threshold: 80,
        };
        // Plugging in or switching to Threshold above start_threshold (e.g. 68%)
        // defaults to InhibitCharge (bypass) until capacity drops to <= 21%.
        assert_eq!(
            evaluate(&cfg, &snap(Some(68), true), false),
            PolicyDecision {
                behaviour: ChargeBehaviour::InhibitCharge,
                threshold_charging: false,
            }
        );
        // Reaching <= start_threshold starts a charging cycle.
        assert_eq!(
            evaluate(&cfg, &snap(Some(21), true), false),
            PolicyDecision {
                behaviour: ChargeBehaviour::Auto,
                threshold_charging: true,
            }
        );
        // While in a charging cycle, stays Auto in (21..80).
        assert_eq!(
            evaluate(&cfg, &snap(Some(68), true), true),
            PolicyDecision {
                behaviour: ChargeBehaviour::Auto,
                threshold_charging: true,
            }
        );
        // Reaching >= end_threshold ends the charging cycle and enters bypass.
        assert_eq!(
            evaluate(&cfg, &snap(Some(80), true), true),
            PolicyDecision {
                behaviour: ChargeBehaviour::InhibitCharge,
                threshold_charging: false,
            }
        );
        // Dropping back below 80 stays in bypass until <= 21.
        assert_eq!(
            evaluate(&cfg, &snap(Some(75), true), false),
            PolicyDecision {
                behaviour: ChargeBehaviour::InhibitCharge,
                threshold_charging: false,
            }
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
