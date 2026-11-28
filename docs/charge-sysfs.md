# Lenovo Y700 Gen4 (lenovo,elden) Charging Sysfs Reference

Hardware findings verified on-device (`7.3.6-edge-sm8750`, Armbian trixie arm64).

## Sysfs Nodes (`/sys/class/power_supply/`)

### `battery`
- `charge_behaviour`:
  - Read format: `[auto] inhibit-charge` or `auto [inhibit-charge]`.
  - Write `"auto"` or `"inhibit-charge"`.
  - Observed toggle at 85% battery capacity (adapter connected):
    - Before (`[auto]`): `status=Charging`, `voltage_now=4422000` (4.422 V), `current_now=3491000` (+3.491 A), `qcom-battmgr-usb/online=1`, `qcom-battmgr-usb/current_now=1994000` (1.994 A).
    - After writing `inhibit-charge` (+4s): `status=Not charging`, `voltage_now=4347000`, `current_now=936000` (settling), `qcom-battmgr-usb/online=1`, `qcom-battmgr-usb/current_now=66000` (0.066 A).
    - After writing `auto` (+2s): `status=Charging`, `qcom-battmgr-usb/current_now=1994000`.
- `charge_control_start_threshold` / `charge_control_end_threshold`:
  - Present in sysfs (observed `70` and `80`), **but firmware did NOT stop charging at 85% (+3.491 A)**.
  - Userspace (`lenovo-elden-chargerd`) must enforce threshold hysteresis itself by toggling `charge_behaviour`.
- `capacity`: integer percentage (`0..=100`).
- `status`: `"Charging"`, `"Not charging"`, `"Discharging"`, `"Full"`, etc.
- `voltage_now`: battery voltage in µV (valid).
- `current_now`: battery current in µA; positive = charging, negative = discharging (valid).

### Adapter Online & Power Calculation Caveats
- `qcom-battmgr-usb/online`: `1` when USB adapter is connected, `0` otherwise. Fallback: check `ucsi-source-psy-*/online == 1`.
- **`qcom-battmgr-usb/voltage_now` is bogus** (observed `~99000` µV = 0.099 V while charging). Do NOT use it to compute power; compute battery power from `battery/voltage_now * battery/current_now`.
- **`qcom-battmgr-wls/online` falsely reports `1`** even when no wireless charger is connected. Always ignore `qcom-battmgr-wls`.
