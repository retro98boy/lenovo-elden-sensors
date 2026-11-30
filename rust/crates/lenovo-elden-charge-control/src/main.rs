// SPDX-License-Identifier: GPL-3.0-or-later
use lenovo_elden_common::config::SAFETY_MIN_PERCENT;
use lenovo_elden_common::dbus::{BUS_NAME, INTERFACE_NAME, OBJECT_PATH};
use slint::ComponentHandle;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use zbus::{Connection, Proxy};

const RELEASES_URL: &str = "https://github.com/retro98boy/lenovo-elden-sensors/releases";

slint::include_modules!();

enum UiCommand {
    Apply { mode: String, start: u8, end: u8 },
    Refresh { sync_controls: bool },
}

struct SnapshotMsg {
    online: bool,
    mode: String,
    start: u8,
    end: u8,
    battery_percent: i32,
    status: String,
    voltage_mv: i32,
    current_ma: i32,
    power_mw: i32,
    adapter_online: bool,
    bypass_active: bool,
    banner: String,
}

fn localize_status(raw: &str, zh: bool) -> String {
    if !zh {
        return raw.to_string();
    }
    match raw {
        "Charging" => "充电中".to_string(),
        "Discharging" => "放电中".to_string(),
        "Not charging" => "未充电".to_string(),
        "Full" => "已充满".to_string(),
        "Offline" => "离线".to_string(),
        "Unknown" => "未知".to_string(),
        other => other.to_string(),
    }
}

fn localize_mode(mode: &str, zh: bool) -> &str {
    if zh {
        match mode {
            "auto" => "正常充电",
            "hold" => "立即旁路",
            "threshold" => "阈值旁路",
            other => other,
        }
    } else {
        match mode {
            "auto" => "Normal",
            "hold" => "Bypass Now",
            "threshold" => "Threshold",
            other => other,
        }
    }
}

async fn read_snapshot(proxy: &Proxy<'_>, zh: bool) -> Result<SnapshotMsg, zbus::Error> {
    let mode: String = proxy.get_property("Mode").await?;
    let start: u8 = proxy.get_property("StartThreshold").await?;
    let end: u8 = proxy.get_property("EndThreshold").await?;
    let battery_percent: i32 = proxy.get_property("BatteryPercent").await?;
    let raw_status: String = proxy.get_property("Status").await?;
    let voltage_mv: i32 = proxy.get_property("VoltageMv").await?;
    let current_ma: i32 = proxy.get_property("CurrentMa").await?;
    let power_mw: i32 = proxy.get_property("PowerMw").await?;
    let adapter_online: bool = proxy.get_property("AdapterOnline").await?;
    let bypass_active: bool = proxy.get_property("BypassActive").await?;
    let last_error: String = proxy.get_property("LastError").await?;

    let banner = if !last_error.is_empty() {
        if zh {
            format!("后台服务错误：{last_error}")
        } else {
            format!("Daemon error: {last_error}")
        }
    } else if bypass_active {
        if zh {
            "旁路供电已激活：由适配器直接供电，电池不充电。".to_string()
        } else {
            "Bypass active: adapter powers system without charging battery.".to_string()
        }
    } else if zh {
        format!("后台服务在线（当前模式：{}）。", localize_mode(&mode, true))
    } else {
        format!("Daemon online (mode: {}).", localize_mode(&mode, false))
    };

    Ok(SnapshotMsg {
        online: true,
        mode,
        start,
        end,
        battery_percent,
        status: localize_status(&raw_status, zh),
        voltage_mv,
        current_ma,
        power_mw,
        adapter_online,
        bypass_active,
        banner,
    })
}

fn push_snapshot(weak: &slint::Weak<AppWindow>, msg: SnapshotMsg, sync_controls: bool) {
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        let Some(app) = weak.upgrade() else {
            return;
        };
        app.set_daemon_online(msg.online);
        app.set_battery_percent(msg.battery_percent);
        app.set_charge_status(msg.status.into());
        app.set_adapter_online(msg.adapter_online);
        app.set_bypass_active(msg.bypass_active);
        app.set_voltage_text(format!("{:.2} V", msg.voltage_mv as f64 / 1000.0).into());
        app.set_current_text(format!("{:+.2} A", msg.current_ma as f64 / 1000.0).into());
        app.set_power_text(format!("{:+.2} W", msg.power_mw as f64 / 1000.0).into());
        app.set_banner_text(msg.banner.into());
        if sync_controls && msg.online {
            app.set_selected_mode(msg.mode.into());
            app.set_start_threshold(f32::from(msg.start));
            app.set_end_threshold(f32::from(msg.end));
        }
    });
}

fn push_feedback(weak: &slint::Weak<AppWindow>, text: String) {
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = weak.upgrade() {
            app.set_feedback_text(text.into());
        }
    });
}

fn offline_msg(err: &str, zh: bool) -> SnapshotMsg {
    let banner = if zh {
        format!("lenovo-elden-chargerd 未运行（{err}）。请启动 lenovo-elden-chargerd.service。")
    } else {
        format!("lenovo-elden-chargerd is offline ({err}). Start lenovo-elden-chargerd.service.")
    };
    SnapshotMsg {
        online: false,
        mode: "auto".to_string(),
        start: 70,
        end: 80,
        battery_percent: -1,
        status: localize_status("Offline", zh),
        voltage_mv: 0,
        current_ma: 0,
        power_mw: 0,
        adapter_online: false,
        bypass_active: false,
        banner,
    }
}

fn spawn_dbus_worker(
    weak: slint::Weak<AppWindow>,
    rx: mpsc::Receiver<UiCommand>,
    zh_flag: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");

        rt.block_on(async move {
            let mut proxy_opt: Option<Proxy<'static>> = None;
            let mut first_sync = true;

            loop {
                let zh = zh_flag.load(Ordering::Relaxed);
                if proxy_opt.is_none() {
                    if let Ok(conn) = Connection::system().await {
                        if let Ok(p) =
                            Proxy::new(&conn, BUS_NAME, OBJECT_PATH, INTERFACE_NAME).await
                        {
                            proxy_opt = Some(p);
                        }
                    }
                }

                if let Some(ref proxy) = proxy_opt {
                    match read_snapshot(proxy, zh).await {
                        Ok(snap) => {
                            push_snapshot(&weak, snap, first_sync);
                            first_sync = false;
                        }
                        Err(e) => {
                            push_snapshot(&weak, offline_msg(&e.to_string(), zh), false);
                            proxy_opt = None;
                            first_sync = true;
                        }
                    }
                } else {
                    push_snapshot(&weak, offline_msg("system D-Bus unavailable", zh), false);
                }

                // Wait up to 2s while draining UI commands promptly.
                for _ in 0..20 {
                    loop {
                        let cmd = match rx.try_recv() {
                            Ok(cmd) => cmd,
                            Err(mpsc::TryRecvError::Empty) => break,
                            Err(mpsc::TryRecvError::Disconnected) => return,
                        };
                        let zh = zh_flag.load(Ordering::Relaxed);
                        if proxy_opt.is_none() {
                            if let Ok(conn) = Connection::system().await {
                                if let Ok(p) =
                                    Proxy::new(&conn, BUS_NAME, OBJECT_PATH, INTERFACE_NAME).await
                                {
                                    proxy_opt = Some(p);
                                }
                            }
                        }
                        match cmd {
                            UiCommand::Refresh { sync_controls } => {
                                if let Some(ref proxy) = proxy_opt {
                                    match read_snapshot(proxy, zh).await {
                                        Ok(snap) => push_snapshot(&weak, snap, sync_controls),
                                        Err(e) => {
                                            push_snapshot(
                                                &weak,
                                                offline_msg(&e.to_string(), zh),
                                                false,
                                            );
                                            proxy_opt = None;
                                            first_sync = true;
                                        }
                                    }
                                } else {
                                    push_snapshot(
                                        &weak,
                                        offline_msg("system D-Bus unavailable", zh),
                                        false,
                                    );
                                }
                            }
                            UiCommand::Apply { mode, start, end } => {
                                if let Some(ref proxy) = proxy_opt {
                                    match proxy
                                        .call::<_, _, ()>("SetPolicy", &(mode, start, end))
                                        .await
                                    {
                                        Ok(()) => {
                                            let msg = if zh {
                                                "策略已应用。"
                                            } else {
                                                "Policy applied."
                                            };
                                            push_feedback(&weak, msg.to_string());
                                            if let Ok(snap) = read_snapshot(proxy, zh).await {
                                                push_snapshot(&weak, snap, true);
                                            }
                                        }
                                        Err(e) => {
                                            let msg = if zh {
                                                format!("应用失败：{e}")
                                            } else {
                                                format!("Failed: {e}")
                                            };
                                            push_feedback(&weak, msg);
                                        }
                                    }
                                } else {
                                    let msg = if zh {
                                        "后台服务离线。"
                                    } else {
                                        "Daemon offline."
                                    };
                                    push_feedback(&weak, msg.to_string());
                                }
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        });
    });
}

fn main() -> Result<(), slint::PlatformError> {
    let app = AppWindow::new()?;
    app.set_app_version(env!("CARGO_PKG_VERSION").into());
    app.set_releases_url(RELEASES_URL.into());
    let (tx, rx) = mpsc::channel::<UiCommand>();
    let zh_flag = Arc::new(AtomicBool::new(false));

    app.on_open_releases(move || {
        let _ = Command::new("xdg-open").arg(RELEASES_URL).spawn();
    });

    let tx_apply = tx.clone();
    let weak_apply = app.as_weak();
    let zh_apply = Arc::clone(&zh_flag);
    app.on_apply_policy(move |mode, start, end| {
        if start <= i32::from(SAFETY_MIN_PERCENT) || start >= end || end > 100 {
            if let Some(a) = weak_apply.upgrade() {
                let msg = if zh_apply.load(Ordering::Relaxed) {
                    format!(
                        "阈值无效：必须满足 {SAFETY_MIN_PERCENT} < 开始阈值 < 停止阈值 <= 100。"
                    )
                } else {
                    format!(
                        "Invalid thresholds: require {SAFETY_MIN_PERCENT} < start < end <= 100."
                    )
                };
                a.set_feedback_text(msg.into());
            }
            return;
        }
        let _ = tx_apply.send(UiCommand::Apply {
            mode: mode.to_string(),
            start: start as u8,
            end: end as u8,
        });
    });

    let tx_refresh = tx.clone();
    app.on_refresh_now(move || {
        let _ = tx_refresh.send(UiCommand::Refresh {
            sync_controls: true,
        });
    });

    let zh_lang = Arc::clone(&zh_flag);
    let weak_lang = app.as_weak();
    app.on_language_changed(move |zh| {
        zh_lang.store(zh, Ordering::Relaxed);
        if let Some(a) = weak_lang.upgrade() {
            a.set_feedback_text("".into());
        }
        let _ = tx.send(UiCommand::Refresh {
            sync_controls: false,
        });
    });

    spawn_dbus_worker(app.as_weak(), rx, zh_flag);
    app.run()
}
