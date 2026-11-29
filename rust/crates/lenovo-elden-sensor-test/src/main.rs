// SPDX-License-Identifier: GPL-3.0-or-later
mod collector;

use collector::{CollectorHandle, SENSORS};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const RELEASES_URL: &str = "https://github.com/retro98boy/lenovo-elden-sensors/releases";

slint::include_modules!();

fn session_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    home.join("lenovo-elden-sensor-tests").join(ts.to_string())
}

fn build_cards(handle: Option<&CollectorHandle>, zh: bool) -> Vec<SensorCardData> {
    let locked = handle.and_then(|h| h.state.lock().ok());
    SENSORS
        .iter()
        .map(|spec| {
            let (value, meta) = if let Some(ref st) = locked {
                if let Some(r) = st.readings.get(spec.key) {
                    let meta_str = if zh {
                        format!(
                            "上报次数：{}    上次更新：{:.1}秒前",
                            r.count,
                            r.updated_at.elapsed().as_secs_f32()
                        )
                    } else {
                        format!(
                            "Reports: {}    Last update: {:.1}s ago",
                            r.count,
                            r.updated_at.elapsed().as_secs_f32()
                        )
                    };
                    let text = if zh && r.text == "Discovered; waiting for data / trigger" {
                        "已发现，等待数据或触发".to_string()
                    } else {
                        r.text.clone()
                    };
                    (text, meta_str)
                } else if zh {
                    ("等待数据...".to_string(), "上报次数：0".to_string())
                } else {
                    ("Waiting...".to_string(), "Reports: 0".to_string())
                }
            } else if zh {
                ("未启动".to_string(), "上报次数：0".to_string())
            } else {
                ("Not started".to_string(), "Reports: 0".to_string())
            };
            SensorCardData {
                title: if zh { spec.title_zh } else { spec.title }.into(),
                hint: if zh { spec.hint_zh } else { spec.hint }.into(),
                value: value.into(),
                meta: meta.into(),
            }
        })
        .collect()
}

fn refresh_model(model: &VecModel<SensorCardData>, handle: Option<&CollectorHandle>, zh: bool) {
    let cards = build_cards(handle, zh);
    for (idx, card) in cards.into_iter().enumerate() {
        model.set_row_data(idx, card);
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let app = AppWindow::new()?;
    app.set_app_version(env!("CARGO_PKG_VERSION").into());
    app.set_releases_url(RELEASES_URL.into());
    app.on_open_releases(move || {
        let _ = Command::new("xdg-open").arg(RELEASES_URL).spawn();
    });
    let active: Rc<RefCell<Option<CollectorHandle>>> = Rc::new(RefCell::new(None));
    let zh_state = Rc::new(Cell::new(false));
    let model = Rc::new(VecModel::from(build_cards(None, false)));
    app.set_sensors(ModelRc::from(model.clone()));

    {
        let active_t = Rc::clone(&active);
        let zh_t = Rc::clone(&zh_state);
        let model_t = Rc::clone(&model);
        let weak = app.as_weak();
        app.on_toggle_collect(move || {
            let Some(a) = weak.upgrade() else {
                return;
            };
            let zh = zh_t.get();
            let mut slot = active_t.borrow_mut();
            if let Some(h) = slot.take() {
                let _ = h.save_summary();
                h.stop();
                a.set_running(false);
                a.set_status_text(if zh { "已停止。" } else { "Stopped." }.into());
                refresh_model(&model_t, None, zh);
            } else {
                let dir = session_dir();
                let h = CollectorHandle::start(dir);
                *slot = Some(h);
                a.set_running(true);
                a.set_status_text(
                    if zh {
                        "采集中，向下滚动查看全部传感器。"
                    } else {
                        "Collecting. Scroll for all sensors."
                    }
                    .into(),
                );
            }
        });
    }

    {
        let active_r = Rc::clone(&active);
        let zh_r = Rc::clone(&zh_state);
        let weak = app.as_weak();
        app.on_rearm_sig_motion(move || {
            if let Some(ref mut h) = *active_r.borrow_mut() {
                h.rearm();
                if let Some(a) = weak.upgrade() {
                    a.set_status_text(
                        if zh_r.get() {
                            "显著运动已重置：请静置 15 秒后再拿起走动。"
                        } else {
                            "Significant motion rearmed; rest still, then walk."
                        }
                        .into(),
                    );
                }
            }
        });
    }

    {
        let active_s = Rc::clone(&active);
        let zh_s = Rc::clone(&zh_state);
        let weak = app.as_weak();
        app.on_save_results(move || {
            let Some(a) = weak.upgrade() else {
                return;
            };
            let zh = zh_s.get();
            if let Some(ref h) = *active_s.borrow() {
                match h.save_summary() {
                    Ok(p) => {
                        let msg = if zh {
                            format!("已保存至：{}", p.display())
                        } else {
                            format!("Saved to: {}", p.display())
                        };
                        a.set_status_text(msg.into());
                    }
                    Err(e) => {
                        let msg = if zh {
                            format!("保存失败：{e}")
                        } else {
                            format!("Save failed: {e}")
                        };
                        a.set_status_text(msg.into());
                    }
                }
            } else {
                a.set_status_text(
                    if zh {
                        "请先开始采集再保存。"
                    } else {
                        "Start collection before saving."
                    }
                    .into(),
                );
            }
        });
    }

    {
        let active_q = Rc::clone(&active);
        let weak = app.as_weak();
        app.on_quit_app(move || {
            if let Some(h) = active_q.borrow_mut().take() {
                let _ = h.save_summary();
                h.stop();
            }
            if let Some(a) = weak.upgrade() {
                let _ = a.hide();
            }
        });
    }

    {
        let active_l = Rc::clone(&active);
        let zh_l = Rc::clone(&zh_state);
        let model_l = Rc::clone(&model);
        let weak = app.as_weak();
        app.on_language_changed(move |zh| {
            zh_l.set(zh);
            let slot = active_l.borrow();
            refresh_model(&model_l, slot.as_ref(), zh);
            if let Some(a) = weak.upgrade() {
                let status = if slot.is_some() {
                    if zh {
                        "采集中，向下滚动查看全部传感器。"
                    } else {
                        "Collecting. Scroll for all sensors."
                    }
                } else if zh {
                    "点击“开始”。上报次数不代表测试通过。"
                } else {
                    "Press Start. Report counts do not mean a test passed."
                };
                a.set_status_text(status.into());
            }
        });
    }

    let timer = slint::Timer::default();
    {
        let active_tick = Rc::clone(&active);
        let zh_tick = Rc::clone(&zh_state);
        let model_tick = Rc::clone(&model);
        let weak = app.as_weak();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(250),
            move || {
                let slot = active_tick.borrow();
                if let Some(ref h) = *slot {
                    refresh_model(&model_tick, Some(h), zh_tick.get());
                    if let (Some(a), Ok(mut st)) = (weak.upgrade(), h.state.lock()) {
                        if let Some(notice) = st.collector_notice.take() {
                            a.set_status_text(notice.into());
                        }
                    }
                }
            },
        );
    }

    app.run()
}
