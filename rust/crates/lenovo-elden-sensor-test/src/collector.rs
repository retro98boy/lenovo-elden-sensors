// SPDX-License-Identifier: GPL-3.0-or-later
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zbus::{Connection, Proxy};

const EV_SYN: u16 = 0;
const EV_ABS: u16 = 3;
const EV_SW: u16 = 5;

pub const VIRTUAL_TYPES: &str = "gravity,rotv,game_rv,geomag_rv,pedometer,step_detect,tilt,amd,rmd";

pub struct SensorSpec {
    pub key: &'static str,
    pub title: &'static str,
    pub hint: &'static str,
    pub title_zh: &'static str,
    pub hint_zh: &'static str,
}

pub const SENSORS: &[SensorSpec] = &[
    SensorSpec {
        key: "accelerometer",
        title: "Accelerometer",
        hint: "Tilt the tablet. XYZ should change; the magnitude at rest should be about 9.81 m/s².",
        title_zh: "加速度计",
        hint_zh: "倾斜平板，XYZ 应随之变化；静止时合加速度约为 9.81 m/s²。",
    },
    SensorSpec {
        key: "gyroscope",
        title: "Gyroscope",
        hint: "Rotate the tablet, then hold still. Angular velocity should change, then approach zero.",
        title_zh: "陀螺仪",
        hint_zh: "旋转平板后保持静止，角速度应先变化再趋近于零。",
    },
    SensorSpec {
        key: "light",
        title: "Ambient light",
        hint: "Cover and uncover the light sensor. The lux reading should decrease and increase.",
        title_zh: "环境光传感器",
        hint_zh: "遮挡与移开光线传感器，照度（lux）读数应随之降低和升高。",
    },
    SensorSpec {
        key: "proximity",
        title: "Proximity",
        hint: "Move your hand toward and away from the sensor. Near should switch between 1 and 0.",
        title_zh: "距离传感器",
        hint_zh: "用手靠近与远离传感器，状态应在接近（1）和远离（0）间切换。",
    },
    SensorSpec {
        key: "hall",
        title: "Hall / Magnetic cover",
        hint: "Close and open the magnetic cover. Check that CLOSED and OPEN match the cover.",
        title_zh: "霍尔 / 磁吸保护套",
        hint_zh: "合上和打开磁吸保护套，检查 CLOSED 与 OPEN 是否与实际一致。",
    },
    SensorSpec {
        key: "compass",
        title: "Compass",
        hint: "Rotate the tablet horizontally. Heading should change; this alone does not prove calibration accuracy.",
        title_zh: "电子罗盘",
        hint_zh: "水平旋转平板，航向角应变化（此项仅确认有数据，不代表校准精度）。",
    },
    SensorSpec {
        key: "orientation",
        title: "Screen orientation",
        hint: "Hold upright and rotate through four orientations. A flat tablet can report undefined.",
        title_zh: "屏幕方向",
        hint_zh: "竖直握持并依次旋转四个方向；平放时可能报告 undefined。",
    },
    SensorSpec {
        key: "gravity",
        title: "Gravity",
        hint: "Tilt slowly. XYZ should change while the vector magnitude stays near 9.81 m/s².",
        title_zh: "重力传感器",
        hint_zh: "缓慢倾斜，XYZ 应变化且矢量模长保持在 9.81 m/s² 左右。",
    },
    SensorSpec {
        key: "linear_acceleration",
        title: "Linear acceleration",
        hint: "Move gently without rotating, then stop. Values should change, then approach zero.",
        title_zh: "线性加速度",
        hint_zh: "不旋转地轻移平板后停下，数值应先变化再趋近于零。",
    },
    SensorSpec {
        key: "rotv",
        title: "Rotation vector",
        hint: "Rotate slowly. Quaternion XYZW should change; norm should stay near 1. Accuracy 0 means unreliable.",
        title_zh: "旋转矢量",
        hint_zh: "缓慢旋转，四元数 XYZW 应变化且 norm 接近 1（acc=0 表示不可靠）。",
    },
    SensorSpec {
        key: "game_rv",
        title: "Game rotation vector",
        hint: "Rotate slowly. Quaternion XYZW should change; norm should stay near 1.",
        title_zh: "游戏旋转矢量",
        hint_zh: "缓慢旋转，四元数 XYZW 应变化且 norm 接近 1。",
    },
    SensorSpec {
        key: "geomag_rv",
        title: "Geomagnetic rotation vector",
        hint: "Rotate slowly. Quaternion XYZW should change; accuracy 0 means unreliable.",
        title_zh: "地磁旋转矢量",
        hint_zh: "缓慢旋转，四元数 XYZW 应变化（acc=0 表示不可靠）。",
    },
    SensorSpec {
        key: "pedometer",
        title: "Step counter",
        hint: "Walk normally and count your steps. Compare with DELTA; shaking is not a valid walking test.",
        title_zh: "计步器",
        hint_zh: "正常步行并默数步数，对比 DELTA 增量；摇晃不视为有效步行测试。",
    },
    SensorSpec {
        key: "step_detect",
        title: "Step detector",
        hint: "Walk normally. Report count should increase. Non-walking movements can cause false detections.",
        title_zh: "步态检测",
        hint_zh: "正常步行时上报次数应增加；非步行晃动可能产生误触发。",
    },
    SensorSpec {
        key: "sig_motion",
        title: "Significant motion",
        hint: "Press Rearm, rest for 15 seconds, then pick up and walk. Fires once; rearm to repeat.",
        title_zh: "显著运动",
        hint_zh: "点击“重置显著运动”后静置 15 秒，再拿起走动；仅触发一次，需重置后复测。",
    },
    SensorSpec {
        key: "tilt",
        title: "Tilt detector",
        hint: "Start flat, then lift upright. Watch for TRIGGERED and an increased report count.",
        title_zh: "抬起/倾斜检测",
        hint_zh: "从平放抬起至竖直，观察是否出现 TRIGGERED 且上报次数增加。",
    },
    SensorSpec {
        key: "amd",
        title: "Absolute motion detector",
        hint: "Alternate between resting and moving. Watch stationary / motion transitions.",
        title_zh: "绝对运动检测",
        hint_zh: "在静止与移动之间交替，观察 stationary / motion 状态切换。",
    },
    SensorSpec {
        key: "rmd",
        title: "Relative motion detector",
        hint: "Alternate between resting and moving. Watch stationary / motion transitions.",
        title_zh: "相对运动检测",
        hint_zh: "在静止与移动之间交替，观察 stationary / motion 状态切换。",
    },
];

#[derive(Debug, Clone)]
pub struct SensorReading {
    pub text: String,
    pub count: u64,
    pub updated_at: Instant,
}

#[derive(Debug, Default)]
pub struct CollectorState {
    pub readings: HashMap<String, SensorReading>,
    pub initial_steps: Option<u64>,
    pub collector_notice: Option<String>,
    pub log_file: Option<File>,
}

impl CollectorState {
    pub fn update(&mut self, key: &str, text: String) {
        self.log_event(key, &text);
        let entry = self
            .readings
            .entry(key.to_string())
            .or_insert_with(|| SensorReading {
                text: String::new(),
                count: 0,
                updated_at: Instant::now(),
            });
        entry.count += 1;
        entry.text = text;
        entry.updated_at = Instant::now();
    }

    pub fn set_discovered(&mut self, key: &str) {
        self.readings
            .entry(key.to_string())
            .or_insert_with(|| SensorReading {
                text: "Discovered; waiting for data / trigger".to_string(),
                count: 0,
                updated_at: Instant::now(),
            });
    }

    fn log_event(&mut self, source: &str, data: &str) {
        #[derive(Serialize)]
        struct LogRow<'a> {
            time: u64,
            source: &'a str,
            data: &'a str,
        }
        if let Some(ref mut f) = self.log_file {
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if let Ok(line) = serde_json::to_string(&LogRow {
                time: ts,
                source,
                data,
            }) {
                let _ = writeln!(f, "{line}");
            }
        }
    }
}

fn format_vec(vals: &[f64]) -> String {
    vals.iter()
        .map(|v| format!("{v:+.3}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Parses one JSON line emitted by `ssc-virtual` / `lenovo-elden-sensors-virtual`
/// and applies any updates to `state`.
pub fn apply_virtual_json(state: &mut CollectorState, line: &str) -> Result<(), String> {
    let obj: Value = serde_json::from_str(line).map_err(|e| format!("invalid JSON: {e}"))?;
    let name = obj
        .get("sensor")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing sensor field".to_string())?;

    if obj.get("discovered").and_then(Value::as_bool) == Some(true) {
        state.set_discovered(name);
        if name == "gravity" {
            state.set_discovered("linear_acceleration");
        }
        return Ok(());
    }

    if name == "gravity" {
        if let Some(g) = obj.get("gravity").and_then(Value::as_array) {
            let vals: Vec<f64> = g.iter().filter_map(Value::as_f64).collect();
            state.update("gravity", format!("{} m/s²", format_vec(&vals)));
        }
        if let Some(la) = obj.get("linear_acceleration").and_then(Value::as_array) {
            let vals: Vec<f64> = la.iter().filter_map(Value::as_f64).collect();
            state.update("linear_acceleration", format!("{} m/s²", format_vec(&vals)));
        }
        return Ok(());
    }

    if let Some(q_arr) = obj.get("quaternion_xyzw").and_then(Value::as_array) {
        let q: Vec<f64> = q_arr.iter().filter_map(Value::as_f64).collect();
        let norm = q.iter().map(|x| x * x).sum::<f64>().sqrt();
        let acc = obj.get("accuracy").and_then(Value::as_i64).unwrap_or(0);
        state.update(name, format!("{} norm={norm:.3} acc={acc}", format_vec(&q)));
        return Ok(());
    }

    if name == "pedometer" {
        if let Some(steps) = obj.get("steps").and_then(Value::as_u64) {
            let init = *state.initial_steps.get_or_insert(steps);
            let delta = steps.saturating_sub(init);
            state.update("pedometer", format!("SSC={steps} DELTA={delta}"));
        }
        return Ok(());
    }

    if let Some(st) = obj.get("state").and_then(Value::as_str) {
        state.update(name, st.to_string());
        return Ok(());
    }

    if obj.get("triggered").and_then(Value::as_bool) == Some(true) {
        let suffix = if name == "sig_motion" {
            " (use Rearm)"
        } else {
            ""
        };
        state.update(name, format!("TRIGGERED{suffix}"));
    }

    Ok(())
}

fn update_motion(
    state: &Arc<Mutex<CollectorState>>,
    axes: &[i32; 6],
    update_accel: bool,
    update_gyro: bool,
) {
    if let Ok(mut st) = state.lock() {
        if update_accel {
            let acc = [
                axes[0] as f64 * 9.80665 / 256.0,
                axes[1] as f64 * 9.80665 / 256.0,
                axes[2] as f64 * 9.80665 / 256.0,
            ];
            st.update("accelerometer", format!("{} m/s²", format_vec(&acc)));
        }
        if update_gyro {
            let gyr = [
                axes[3] as f64 / 1024.0,
                axes[4] as f64 / 1024.0,
                axes[5] as f64 / 1024.0,
            ];
            st.update("gyroscope", format!("{} rad/s", format_vec(&gyr)));
        }
    }
}

fn read_evdev_loop(
    path: &str,
    is_motion: bool,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<CollectorState>>,
) {
    let Ok(mut file) = File::open(path) else {
        if let Ok(mut st) = state.lock() {
            st.collector_notice = Some(format!(
                "Cannot open {path} (check udev uaccess / permissions)."
            ));
        }
        return;
    };

    let fd = file.as_raw_fd();
    let mut axes = [0i32; 6];
    let mut accel_dirty = false;
    let mut gyro_dirty = false;
    if is_motion {
        for (axis, slot) in axes.iter_mut().enumerate() {
            let mut absinfo = [0i32; 6];
            let req = (0x8018_4540u64 + axis as u64) as libc::c_ulong;
            let rc = unsafe { libc::ioctl(fd, req, absinfo.as_mut_ptr()) };
            if rc >= 0 {
                *slot = absinfo[0];
            }
        }
        update_motion(&state, &axes, true, true);
    } else {
        let mut sw = [0u8; 4];
        let rc = unsafe { libc::ioctl(fd, 0x8004_451bu64 as libc::c_ulong, sw.as_mut_ptr()) };
        if rc >= 0 {
            if let Ok(mut st) = state.lock() {
                st.update(
                    "hall",
                    if (sw[0] & 1) != 0 { "CLOSED" } else { "OPEN" }.to_string(),
                );
            }
        }
    }

    let ev_size = std::mem::size_of::<libc::input_event>();
    let mut buf = vec![0u8; ev_size * 32];
    while !stop.load(Ordering::Relaxed) {
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut pfd, 1, 250) };
        if ready <= 0 {
            continue;
        }
        let Ok(n) = file.read(&mut buf) else {
            break;
        };
        if n == 0 {
            break;
        }
        for chunk in buf[..n].chunks_exact(ev_size) {
            let ev: libc::input_event =
                unsafe { std::ptr::read_unaligned(chunk.as_ptr() as *const libc::input_event) };
            if is_motion {
                if ev.type_ == EV_ABS && (ev.code as usize) < 6 {
                    axes[ev.code as usize] = ev.value;
                    if ev.code < 3 {
                        accel_dirty = true;
                    } else {
                        gyro_dirty = true;
                    }
                } else if ev.type_ == EV_SYN && ev.code == 0 && (accel_dirty || gyro_dirty) {
                    update_motion(&state, &axes, accel_dirty, gyro_dirty);
                    accel_dirty = false;
                    gyro_dirty = false;
                }
            } else if ev.type_ == EV_SW && ev.code == 0 {
                if let Ok(mut st) = state.lock() {
                    st.update(
                        "hall",
                        if ev.value != 0 { "CLOSED" } else { "OPEN" }.to_string(),
                    );
                }
            }
        }
    }
}

fn run_sensor_proxy_loop(stop: Arc<AtomicBool>, state: Arc<Mutex<CollectorState>>) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    rt.block_on(async move {
        let Ok(conn) = Connection::system().await else {
            return;
        };
        let Ok(proxy) = Proxy::new(
            &conn,
            "net.hadess.SensorProxy",
            "/net/hadess/SensorProxy",
            "net.hadess.SensorProxy",
        )
        .await
        else {
            return;
        };

        let _ = proxy.call::<_, _, ()>("ClaimAccelerometer", &()).await;
        let _ = proxy.call::<_, _, ()>("ClaimLight", &()).await;
        let _ = proxy.call::<_, _, ()>("ClaimProximity", &()).await;

        let compass_proxy = Proxy::new(
            &conn,
            "net.hadess.SensorProxy",
            "/net/hadess/SensorProxy/Compass",
            "net.hadess.SensorProxy.Compass",
        )
        .await
        .ok();
        if let Some(ref cp) = compass_proxy {
            let _ = cp.call::<_, _, ()>("ClaimCompass", &()).await;
        }

        let mut last_light = String::new();
        let mut last_prox = String::new();
        let mut last_orient = String::new();
        let mut last_compass = String::new();

        while !stop.load(Ordering::Relaxed) {
            if proxy
                .get_property::<bool>("HasAmbientLight")
                .await
                .unwrap_or(false)
            {
                if let Ok(lux) = proxy.get_property::<f64>("LightLevel").await {
                    let s = format!("{lux:.1} lux");
                    if s != last_light {
                        last_light = s.clone();
                        if let Ok(mut st) = state.lock() {
                            st.update("light", s);
                        }
                    }
                }
            }
            if proxy
                .get_property::<bool>("HasProximity")
                .await
                .unwrap_or(false)
            {
                if let Ok(near) = proxy.get_property::<bool>("ProximityNear").await {
                    let s = if near { "Near (1)" } else { "Far (0)" }.to_string();
                    if s != last_prox {
                        last_prox = s.clone();
                        if let Ok(mut st) = state.lock() {
                            st.update("proximity", s);
                        }
                    }
                }
            }
            if proxy
                .get_property::<bool>("HasAccelerometer")
                .await
                .unwrap_or(false)
            {
                if let Ok(orient) = proxy
                    .get_property::<String>("AccelerometerOrientation")
                    .await
                {
                    if orient != last_orient {
                        last_orient = orient.clone();
                        if let Ok(mut st) = state.lock() {
                            st.update("orientation", orient);
                        }
                    }
                }
            }
            if let Some(ref cp) = compass_proxy {
                if cp.get_property::<bool>("HasCompass").await.unwrap_or(false) {
                    if let Ok(heading) = cp.get_property::<f64>("CompassHeading").await {
                        let s = format!("{heading:.1}°");
                        if s != last_compass {
                            last_compass = s.clone();
                            if let Ok(mut st) = state.lock() {
                                st.update("compass", s);
                            }
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }

        let _ = proxy.call::<_, _, ()>("ReleaseAccelerometer", &()).await;
        let _ = proxy.call::<_, _, ()>("ReleaseLight", &()).await;
        let _ = proxy.call::<_, _, ()>("ReleaseProximity", &()).await;
        if let Some(ref cp) = compass_proxy {
            let _ = cp.call::<_, _, ()>("ReleaseCompass", &()).await;
        }
    });
}

fn spawn_virtual(
    sensors_arg: &str,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<CollectorState>>,
) -> Option<Child> {
    let bin = if Path::new("/usr/bin/lenovo-elden-sensors-virtual").exists() {
        "/usr/bin/lenovo-elden-sensors-virtual"
    } else {
        "lenovo-elden-sensors-virtual"
    };
    let mut cmd = Command::new(bin);
    cmd.args(["--sensor", sensors_arg, "--timeout", "0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            if let Ok(mut st) = state.lock() {
                st.collector_notice = Some(format!("Virtual sensors unavailable ({bin}: {e})."));
            }
            return None;
        }
    };

    if let Some(stdout) = child.stdout.take() {
        let st_out = Arc::clone(&state);
        let stop_out = Arc::clone(&stop);
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if stop_out.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(mut st) = st_out.lock() {
                    let _ = apply_virtual_json(&mut st, &line);
                }
            }
        });
    }

    if let Some(stderr) = child.stderr.take() {
        let st_err = Arc::clone(&state);
        let stop_err = Arc::clone(&stop);
        std::thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                if stop_err.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(mut st) = st_err.lock() {
                    st.collector_notice = Some(format!("virtual: {line}"));
                }
            }
        });
    }

    Some(child)
}

pub struct CollectorHandle {
    pub state: Arc<Mutex<CollectorState>>,
    pub session_dir: PathBuf,
    stop: Arc<AtomicBool>,
    virtual_child: Option<Child>,
    sig_child: Option<Child>,
}

impl CollectorHandle {
    pub fn start(session_dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&session_dir);
        let log_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(session_dir.join("snapshots.jsonl"))
            .ok();

        let state = Arc::new(Mutex::new(CollectorState {
            log_file,
            ..Default::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));

        let st_m = Arc::clone(&state);
        let stop_m = Arc::clone(&stop);
        std::thread::spawn(move || {
            read_evdev_loop("/dev/input/lenovo-y700-gen4-motion", true, stop_m, st_m);
        });

        let st_h = Arc::clone(&state);
        let stop_h = Arc::clone(&stop);
        std::thread::spawn(move || {
            read_evdev_loop("/dev/input/lenovo-y700-gen4-hall", false, stop_h, st_h);
        });

        let st_p = Arc::clone(&state);
        let stop_p = Arc::clone(&stop);
        std::thread::spawn(move || {
            run_sensor_proxy_loop(stop_p, st_p);
        });

        let virtual_child = spawn_virtual(VIRTUAL_TYPES, Arc::clone(&stop), Arc::clone(&state));
        let sig_child = spawn_virtual("sig_motion", Arc::clone(&stop), Arc::clone(&state));

        Self {
            state,
            session_dir,
            stop,
            virtual_child,
            sig_child,
        }
    }

    pub fn rearm(&mut self) {
        if let Some(mut c) = self.sig_child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.sig_child = spawn_virtual(
            "sig_motion",
            Arc::clone(&self.stop),
            Arc::clone(&self.state),
        );
    }

    pub fn save_summary(&self) -> Result<PathBuf, String> {
        #[derive(Serialize)]
        struct Summary {
            counts: HashMap<String, u64>,
            last_values: HashMap<String, String>,
            warning: &'static str,
        }
        let st = self
            .state
            .lock()
            .map_err(|_| "state poisoned".to_string())?;
        let mut counts = HashMap::new();
        let mut last_values = HashMap::new();
        for (k, v) in &st.readings {
            counts.insert(k.clone(), v.count);
            last_values.insert(k.clone(), v.text.clone());
        }
        let summary = Summary {
            counts,
            last_values,
            warning: "Received data does not prove physical correctness or accuracy.",
        };
        let out_path = self.session_dir.join("summary.json");
        let body = serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?;
        std::fs::write(&out_path, body).map_err(|e| e.to_string())?;
        Ok(out_path)
    }

    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.virtual_child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(mut c) = self.sig_child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for CollectorHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gravity_quaternion_pedometer_and_triggers() {
        let mut st = CollectorState::default();

        apply_virtual_json(&mut st, r#"{"sensor":"gravity","discovered":true}"#).unwrap();
        assert_eq!(
            st.readings["gravity"].text,
            "Discovered; waiting for data / trigger"
        );
        assert_eq!(
            st.readings["linear_acceleration"].text,
            "Discovered; waiting for data / trigger"
        );

        apply_virtual_json(
            &mut st,
            r#"{"sensor":"gravity","gravity":[0.0,0.0,9.81],"linear_acceleration":[0.01,-0.02,0.0]}"#,
        )
        .unwrap();
        assert!(st.readings["gravity"].text.contains("9.810"));
        assert!(st.readings["linear_acceleration"].text.contains("-0.020"));

        apply_virtual_json(
            &mut st,
            r#"{"sensor":"rotv","quaternion_xyzw":[0.0,0.0,0.0,1.0],"accuracy":3}"#,
        )
        .unwrap();
        assert!(st.readings["rotv"].text.contains("norm=1.000 acc=3"));

        apply_virtual_json(&mut st, r#"{"sensor":"pedometer","steps":100}"#).unwrap();
        apply_virtual_json(&mut st, r#"{"sensor":"pedometer","steps":107}"#).unwrap();
        assert_eq!(st.readings["pedometer"].text, "SSC=107 DELTA=7");

        apply_virtual_json(&mut st, r#"{"sensor":"amd","state":"stationary"}"#).unwrap();
        assert_eq!(st.readings["amd"].text, "stationary");

        apply_virtual_json(&mut st, r#"{"sensor":"sig_motion","triggered":true}"#).unwrap();
        assert_eq!(st.readings["sig_motion"].text, "TRIGGERED (use Rearm)");
    }
}
