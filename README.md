# Lenovo Elden sensors and utilities

Sensor support, bypass charging daemon, and graphical utilities for Lenovo Y700 Gen4 (`lenovo,elden`).
Hardware validation currently covers Lenovo Elden only.

## Debian and Ubuntu arm64

This repository builds three `arm64` binary packages from `debian/` for Debian `trixie`, Debian `forky`, and Ubuntu 26.04 (`resolute`):

- `lenovo-elden-sensors`: C input/virtual bridges, private `hexagonrpc`/`libssc`/`iio-sensor-proxy`, vendor runtime data, systemd units, udev rules, and `iio-sensor-proxy` drop-in.
- `lenovo-elden-charge`: Rust bypass charging policy daemon (`lenovo-elden-chargerd`), D-Bus system policy (`org.lenovo.Elden.Charge1`), polkit policy, and systemd service. Supports `Auto`, `Hold`, and `Threshold` modes with a hardcoded 20% safety floor via `/sys/class/power_supply/battery/charge_behaviour`.
- `lenovo-elden-tools`: Two pure-Wayland Rust + Slint bilingual desktop applications (`lenovo-elden-charge-control` and `lenovo-elden-sensor-test`) with desktop entries and icons.

Install build dependencies and build the packages (optionally setting the `~<distro>` version suffix first):

```sh
sudo apt install dpkg-dev build-essential fakeroot
sudo apt build-dep -y .
bash scripts/set-deb-version.sh trixie   # or forky / resolute
DEB_BUILD_OPTIONS="noddebs" dpkg-buildpackage -b -uc -us
```

`debian/rules` fetches immutable revisions from `sources.lock`, applies `patches/`, prepares the Wayland touch CSD patch for `winit` (`scripts/prepare-winit-patch.sh`), builds all C/Meson/CMake and Rust components, and runs unit tests.
Set `SOURCE_MIRROR` to a directory containing Git repositories named `hexagonrpc`, `libssc` and `iio-sensor-proxy`, each containing its pinned commit, for offline source fetching.
All private sensor binaries and libraries are installed under `/usr/share/lenovo-elden-sensors`.
System GLib, QMI, protobuf-c and libc remain dynamic dependencies.
The installed `lenovo-elden-sensors-virtual` wrapper sets `LD_LIBRARY_PATH=/usr/share/lenovo-elden-sensors/lib` itself.

## CMake

CMake builds only the bridges, virtual sensor tool and decoder tests.
It never downloads dependencies, installs systemd units or executes target binaries during cross-compilation.
Build the patched libssc with Meson and expose its pkg-config metadata to CMake. A package-private build can use its `meson-uninstalled` directory through `PKG_CONFIG_PATH`; installing it into a shared target sysroot is not required. When cross-compiling, configure CMake's library search roots to include that private build directory as well as the target sysroot. Build hexagonrpc separately with its upstream Meson build.
Build the patched iio-sensor-proxy with Meson only if D-Bus sensor integration is needed.
Use the revisions and patches in this repository.

```sh
cmake -S . -B build -DCMAKE_INSTALL_PREFIX=/usr/share/lenovo-elden-sensors \
  -DCMAKE_INSTALL_LIBDIR=lib -DBUILD_TESTING=OFF -DINSTALL_RUNTIME_DATA=ON \
  -DCMAKE_TOOLCHAIN_FILE=/path/to/toolchain.cmake
cmake --build build
DESTDIR=/path/to/target cmake --install build
```

Provide host `protoc-c` and target `libssc`, `gio-unix-2.0` and `libprotobuf-c` pkg-config files.
Buildroot supplies the common host tools and target libraries through its dependency packages. The private hexagonrpc/libssc sources can be built within the sensor package.
Extracted files and their checksum manifests are grouped under `vendor/`.
`INSTALL_RUNTIME_DATA=ON` installs the vendor runtime resources and fallback sensor registry snapshot. The Hexagon DSP executables and shared libraries default to `runtime/dsp` below the installation prefix; `DSP_INSTALL_DIR` accepts an absolute path or a path relative to the prefix. Sensor configuration and the fallback registry remain below the prefix.

For Batocera/Buildroot, add `-DDSP_INSTALL_DIR=/lib/firmware/lenovo-elden-sensors/dsp`. These vendor-supplied ELF binaries execute on the Hexagon DSP rather than the Linux application processor and must retain their original bytes. Buildroot's target RPATH sanitizer excludes `/lib/firmware`, protecting the binaries' embedded dynamic-library search paths from modification. Other binary post-processing must be checked separately.

CMake installs the DSP executables and shared libraries into the selected directory and supports `DESTDIR` staging. Distribution initialization scripts must map that directory into the filesystem root supplied to `hexagonrpcd -R` as `dsp/`. The Debian package uses the default layout and packages vendor runtime resources without RPATH sanitization.
CMake generates and installs `lenovo-elden-sensors-virtual`, which sets the private library search path and invokes `ssc-virtual`. Its executable and library paths follow `CMAKE_INSTALL_PREFIX`, `CMAKE_INSTALL_BINDIR` and `CMAKE_INSTALL_LIBDIR`. `WRAPPER_INSTALL_DIR` selects the wrapper destination and defaults to `CMAKE_INSTALL_BINDIR`; Debian and Batocera use `/usr/bin`. Set `INSTALL_CLI_WRAPPER=OFF` to omit it. Configure the final installation prefix before building; the wrapper embeds that prefix, not `DESTDIR`.

For native tests, enable `BUILD_TESTING` and run `ctest --test-dir build --output-on-failure`.

## Service integration

This section assumes the Linux executables, private libraries and vendor runtime resources are already installed.
The examples use `/usr/share/lenovo-elden-sensors`; adapt paths for other distributions.
The Debian `lenovo-elden-sensors` package installs the systemd units, `/usr/libexec/lenovo-elden-sensors-init`, udev rules, `iio-sensor-proxy` drop-in, and GNOME auto-brightness gschema override from `data/`.
Non-Debian / CMake-only distributions (such as Buildroot/Batocera) supply equivalent service definitions and initialization separately.

### Prepare the runtime

Provide `/dev/fastrpc-adsp-secure`, `/dev/uinput`, QRTR support and the running ADSP sensor service.
The proxy also needs a system D-Bus and its installed D-Bus/polkit policies.
Use root for the commands below. Set the library path per service, not globally:

```sh
prefix=/usr/share/lenovo-elden-sensors
```

Before starting `hexagonrpcd`, prepare its `-R` directory with these entries:

| Entry below the root directory | Resource |
| --- | --- |
| `dsp/adsp/` | Executables and shared libraries from the `adsp/` subdirectory of `DSP_INSTALL_DIR` |
| `sensors/config/` | Read-only sensor configuration from `runtime/sensors/config/` |
| `sensors/sns_reg.conf` | Read-only registry configuration from `runtime/sensors/sns_reg.conf` |
| `sensors/state/` | Writable registry copy, including `registry/`, `sns_reg_version` and other metadata |
| `socinfo/` | `/sys/devices/soc0` |

Only registry state should be writable through the DSP mapping; vendor runtime resources must remain read-only.
Prefer calibration from the current device. Use the bundled fallback only when device calibration is unavailable.
Keep state across boots, record its origin separately and warn on every fallback boot.
Never expose Android persist as writable DSP state.

`data/libexec/lenovo-elden-sensors-init` (installed to `/usr/libexec/lenovo-elden-sensors-init` by `lenovo-elden-sensors`) performs this preparation under `/var/lib/hexagonrpc`.
Other distributions must provide equivalent initialization before starting the daemons.

### Startup order

Supervise the long-running processes, either as separate services or as a process group managed by the distribution. These commands run in the foreground; the commands in each code block are separate process invocations.

1. Complete runtime initialization and wait for the FastRPC device.
2. Start the FastRPC userspace file-access daemon:

   ```sh
   env LD_LIBRARY_PATH="$prefix/lib" "$prefix/bin/hexagonrpcd" \
       -f /dev/fastrpc-adsp-secure -d adsp -s -R /var/lib/hexagonrpc
   ```

3. Start the two independent input bridges:

   ```sh
   env LD_LIBRARY_PATH="$prefix/lib" "$prefix/bin/ssc-input" motion
   env LD_LIBRARY_PATH="$prefix/lib" "$prefix/bin/ssc-input" hall
   ```

4. For D-Bus sensor integration, start the private proxy with the distribution's D-Bus service integration:

   ```sh
   env LD_LIBRARY_PATH="$prefix/lib" "$prefix/libexec/iio-sensor-proxy"
   ```

Only one proxy should own `net.hadess.SensorProxy`. Do not run the distribution binary alongside the private one.
The input bridges and proxy subscribe through libssc; they do not read samples from `hexagonrpcd`.
Starting `hexagonrpcd` first provides DSP file access, but does not itself prove SSC discovery has completed.
Use supervised retries for startup failures. Stop sensor clients before stopping `hexagonrpcd`.

Install udev configuration before starting consumers:

- For iio-sensor-proxy, select `ssc-light ssc-proximity ssc-compass` for the secure ADSP FastRPC device.
- For iio-sensor-proxy, select `input-accel` for `Lenovo Y700 Gen4 Motion`, with the board's accelerometer mounting matrix.
- Expose the Hall input separately. Decide explicitly whether `SW_LID` should trigger suspend or display actions.

The `lenovo-elden-sensors` package installs `lenovo-elden-sensors-init.service`,
`lenovo-elden-sensors-rpc.service`, `lenovo-elden-sensors-motion.service`,
`lenovo-elden-sensors-hall.service`, `81-lenovo-elden-sensors.rules`,
`iio-sensor-proxy.service.d/lenovo-elden-sensors.conf`, and
`99-lenovo-elden-auto-brightness.gschema.override`.
`iio-sensor-proxy.service` keeps its distribution name for D-Bus activation;
its drop-in selects the private executable and libraries.
`lenovo-elden-sensors-hall.service` inhibits logind lid actions via `systemd-inhibit`; other systems must choose their own lid policy.

### Data flow

```mermaid
flowchart TD
    subgraph Hardware[Sensor hardware]
        HW[Accelerometer, gyroscope, light and other sensors]
    end

    subgraph Firmware[Qualcomm ADSP - firmware execution]
        DSP[SSC sensor service and sensor algorithms]
    end

    subgraph Kernel[Linux kernel - application processor]
        QRTR[QRTR transport]
        FastRPC[FastRPC driver]
        MotionInput[Motion evdev device]
        HallInput[Hall evdev device]
    end

    subgraph Userspace[Linux userspace - application processor]
        Files[Read-only Hexagon executables, shared libraries and sensor configuration]
        State[Writable registry state]
        RPC[hexagonrpcd - FastRPC userspace file-access daemon]
        Motion[ssc-input motion + libssc]
        Hall[ssc-input hall + libssc]
        Proxy[iio-sensor-proxy + libssc]
        Virtual[ssc-virtual + libssc - on demand]
        Apps[Input applications]
        Policy[Lid policy or input applications]
        Desktop[Desktop clients and monitor-sensor]
        Reader[Application or command-line reader]
    end

    HW --> DSP
    Files --> RPC
    State <--> RPC
    RPC <-->|DSP file requests| FastRPC
    FastRPC <--> DSP
    Motion <-->|QMI messages| QRTR
    Hall <-->|QMI messages| QRTR
    Proxy <-->|QMI: light, proximity, compass| QRTR
    Virtual <-->|QMI messages| QRTR
    QRTR <--> DSP
    Motion -->|uinput| MotionInput
    Hall -->|uinput| HallInput
    MotionInput -->|Acceleration| Proxy
    MotionInput -->|Acceleration and gyro| Apps
    HallInput -->|SW_LID| Policy
    Proxy -->|System D-Bus| Desktop
    Virtual -->|JSON lines| Reader
```

## Sensor interfaces

`ssc-input motion` exposes acceleration as ABS_X/Y/Z at 256 units/g.
Gyroscope events use ABS_RX/RY/RZ at 1024 units/(rad/s).
These event scales describe the current bridge interface, not a guarantee that
generic evdev motion consumers interpret its resolution metadata correctly.
Validate units and axis mappings before using it with an emulator.
Raw axes remain unchanged; `data/udev/81-lenovo-elden-sensors.rules` supplies the accelerometer mount matrix for `iio-sensor-proxy` and `TAG+="uaccess"` permissions for motion and hall input devices.
`ssc-input hall` exposes `SW_LID`; `lenovo-elden-sensors-hall.service` inhibits logind lid actions (non-Debian CMake builds supply their own udev and lid policy).

`ssc-virtual --sensor all --timeout 30` emits newline-delimited JSON.
Gravity reports include gravity XYZ and linear acceleration XYZ, in m/s².
Rotation vectors use quaternion XYZW. Accuracy values remain available to consumers.
Significant motion is one-shot and requires a new subscription after firing.
Step counts are subscription results, not a persistent daily total.

Protocol reference: Qualcomm sensinghub, commit `35cb7c99fd50fc0eb871988a10803266cb8e2889`, `apis/proto/`.
The Lenovo Elden step-detection interface uses event ID 1029 with an empty payload.

## Bypass charging (`lenovo-elden-charge`)

The `lenovo-elden-charge` package runs `/usr/libexec/lenovo-elden-chargerd` (`lenovo-elden-chargerd.service`) to manage `/sys/class/power_supply/battery/charge_behaviour`.

- **Modes**: `auto` (normal charging), `hold` (bypass charging immediately), and `threshold` (hysteresis using `start_threshold` and `end_threshold`, defaulting to `70%` and `80%`).
- **Safety floor**: `SAFETY_MIN_PERCENT = 20` is hardcoded; charging is always restored to `auto` at or below `20%` battery or when the adapter is unplugged.
- **Configuration**: persisted atomically at `/etc/lenovo-elden-charge/config.toml`.
- **D-Bus & polkit**: exposes system D-Bus interface `org.lenovo.Elden.Charge1` at `/org/lenovo/Elden/Charge1`. `SetPolicy(mode, start, end)` is authorized via polkit action `org.lenovo.elden.charge.configure`.
- **Suspend & stop safety**: holds a `systemd-logind` `sleep` delay inhibitor to restore `charge_behaviour=auto` before suspend, and `ExecStopPost` restores `auto` on service stop.

See [`docs/charge-sysfs.md`](docs/charge-sysfs.md) for hardware sysfs verification details.

## Graphical utilities (`lenovo-elden-tools`)

The `lenovo-elden-tools` package installs two pure-Wayland Rust + Slint applications (English default with an in-app English/Chinese toggle), with `.desktop` entries and Adwaita-style SVG icons under `data/`:

- `lenovo-elden-charge-control`: displays live battery/adapter voltage, current, power, and bypass status, and configures charging mode and thresholds via `org.lenovo.Elden.Charge1`.
- `lenovo-elden-sensor-test`: monitors live readings from evdev (`motion` / `hall`), `net.hadess.SensorProxy`, and `lenovo-elden-sensors-virtual`, with significant-motion rearm and JSONL/summary export to `~/lenovo-elden-sensor-tests/<timestamp>/`.

`scripts/prepare-winit-patch.sh` applies `patches/winit-wayland-touch-csd.patch` to `winit 0.30.13` so Wayland touch events on client-side decoration titlebars work natively.

## Release

The workflow builds in Debian `trixie`, Debian `forky`, and Ubuntu 26.04 (`resolute`) on ARM64 runners and produces `<base>~<distro>_arm64.deb` packages plus `SHA256SUMS`.
Manual runs upload per-distro artifacts. A pushed `v*` tag also publishes release assets.
The tag must match `v` followed by the base `x.y.z` version in `debian/changelog` (`dpkg-parsechangelog -S Version | sed 's/~.*//'`).
Review proprietary runtime redistribution rights before publishing a tag.
Runtime data licensing is separate from the GPL-3.0-or-later sources.
See `RUNTIME.md` for provenance.
