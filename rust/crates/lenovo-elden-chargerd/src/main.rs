// SPDX-License-Identifier: GPL-3.0-or-later
use lenovo_elden_common::config::{
    ChargeConfig, ChargeMode, DEFAULT_CONFIG_PATH, SAFETY_MIN_PERCENT,
};
use lenovo_elden_common::dbus::{BUS_NAME, OBJECT_PATH, POLKIT_ACTION};
use lenovo_elden_common::policy::evaluate;
use lenovo_elden_common::sysfs::{ChargeBehaviour, PowerSnapshot, PowerSupply, SysfsPowerSupply};
use std::collections::HashMap;
use std::env;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use zbus::fdo;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::Value;
use zbus::{Connection, Proxy};

#[derive(Debug)]
struct DaemonState {
    config: ChargeConfig,
    config_path: PathBuf,
    snapshot: PowerSnapshot,
    bypass_active: bool,
    threshold_charging: bool,
    sleeping: bool,
    last_error: String,
}

impl DaemonState {
    fn sync_and_apply(&mut self, psy: &dyn PowerSupply) -> bool {
        let prev_snap = self.snapshot.clone();
        let prev_bypass = self.bypass_active;
        let prev_err = self.last_error.clone();

        match psy.read_snapshot() {
            Ok(mut snap) => {
                let (desired, next_charging) = if self.sleeping {
                    (ChargeBehaviour::Auto, false)
                } else {
                    let decision = evaluate(&self.config, &snap, self.threshold_charging);
                    (decision.behaviour, decision.threshold_charging)
                };
                self.threshold_charging = next_charging;
                if snap.behaviour != Some(desired) {
                    if let Err(e) = psy.set_behaviour(desired) {
                        self.last_error = format!("write charge_behaviour={desired}: {e}");
                        if desired != ChargeBehaviour::Auto
                            && psy.set_behaviour(ChargeBehaviour::Auto).is_ok()
                        {
                            snap.behaviour = Some(ChargeBehaviour::Auto);
                        }
                        self.bypass_active = false;
                    } else {
                        self.last_error.clear();
                        snap.behaviour = Some(desired);
                        self.bypass_active = desired == ChargeBehaviour::InhibitCharge;
                    }
                } else {
                    self.last_error.clear();
                    self.bypass_active = desired == ChargeBehaviour::InhibitCharge;
                }
                self.snapshot = snap;
            }
            Err(e) => {
                self.last_error = format!("read power_supply: {e}");
                let _ = psy.set_behaviour(ChargeBehaviour::Auto);
                self.bypass_active = false;
                self.threshold_charging = false;
            }
        }

        self.snapshot != prev_snap
            || self.bypass_active != prev_bypass
            || self.last_error != prev_err
    }
}

struct ChargeInterface {
    state: Arc<Mutex<DaemonState>>,
    psy: Arc<SysfsPowerSupply>,
    conn: Connection,
}

async fn check_polkit(conn: &Connection, sender: &str) -> Result<(), fdo::Error> {
    let dbus_proxy = fdo::DBusProxy::new(conn)
        .await
        .map_err(|e| fdo::Error::Failed(format!("dbus proxy: {e}")))?;
    let bus_name: zbus::names::BusName<'_> = sender
        .try_into()
        .map_err(|e| fdo::Error::InvalidArgs(format!("invalid sender: {e}")))?;
    if matches!(dbus_proxy.get_connection_unix_user(bus_name).await, Ok(0)) {
        return Ok(());
    }

    let polkit = Proxy::new(
        conn,
        "org.freedesktop.PolicyKit1",
        "/org/freedesktop/PolicyKit1/Authority",
        "org.freedesktop.PolicyKit1.Authority",
    )
    .await
    .map_err(|e| fdo::Error::Failed(format!("polkit proxy: {e}")))?;

    let mut subject_details: HashMap<&str, Value<'_>> = HashMap::new();
    subject_details.insert("name", Value::from(sender));
    let subject = ("system-bus-name", subject_details);
    let details: HashMap<&str, &str> = HashMap::new();

    let (authorized, _challenge, _out): (bool, bool, HashMap<String, String>) = polkit
        .call(
            "CheckAuthorization",
            &(subject, POLKIT_ACTION, details, 1u32, ""),
        )
        .await
        .map_err(|e| fdo::Error::AuthFailed(format!("polkit check failed: {e}")))?;

    if authorized {
        Ok(())
    } else {
        Err(fdo::Error::AuthFailed(
            "authorization denied by polkit".to_string(),
        ))
    }
}

#[zbus::interface(name = "org.lenovo.Elden.Charge1")]
impl ChargeInterface {
    #[zbus(property)]
    async fn mode(&self) -> String {
        self.state.lock().await.config.mode.to_string()
    }

    #[zbus(property)]
    async fn start_threshold(&self) -> u8 {
        self.state.lock().await.config.start_threshold
    }

    #[zbus(property)]
    async fn end_threshold(&self) -> u8 {
        self.state.lock().await.config.end_threshold
    }

    #[zbus(property)]
    async fn safety_min_percent(&self) -> u8 {
        SAFETY_MIN_PERCENT
    }

    #[zbus(property)]
    async fn battery_percent(&self) -> i32 {
        self.state
            .lock()
            .await
            .snapshot
            .capacity
            .map_or(-1, i32::from)
    }

    #[zbus(property)]
    async fn status(&self) -> String {
        self.state.lock().await.snapshot.status.clone()
    }

    #[zbus(property)]
    async fn voltage_mv(&self) -> i32 {
        self.state.lock().await.snapshot.voltage_uv.map_or(0, |uv| {
            (uv / 1000).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        })
    }

    #[zbus(property)]
    async fn current_ma(&self) -> i32 {
        self.state.lock().await.snapshot.current_ua.map_or(0, |ua| {
            (ua / 1000).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        })
    }

    #[zbus(property)]
    async fn power_mw(&self) -> i32 {
        self.state.lock().await.snapshot.power_mw.map_or(0, |mw| {
            mw.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        })
    }

    #[zbus(property)]
    async fn adapter_online(&self) -> bool {
        self.state.lock().await.snapshot.adapter_online
    }

    #[zbus(property)]
    async fn bypass_active(&self) -> bool {
        self.state.lock().await.bypass_active
    }

    #[zbus(property)]
    async fn last_error(&self) -> String {
        self.state.lock().await.last_error.clone()
    }

    async fn set_policy(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        mode: String,
        start_threshold: u8,
        end_threshold: u8,
    ) -> fdo::Result<()> {
        let sender = header
            .sender()
            .ok_or_else(|| fdo::Error::AuthFailed("missing D-Bus sender".to_string()))?
            .to_string();
        check_polkit(&self.conn, &sender).await?;

        let parsed_mode: ChargeMode = mode.parse().map_err(fdo::Error::InvalidArgs)?;
        let new_cfg = ChargeConfig {
            mode: parsed_mode,
            start_threshold,
            end_threshold,
        };
        new_cfg.validate().map_err(fdo::Error::InvalidArgs)?;

        {
            let mut st = self.state.lock().await;
            new_cfg
                .save_atomic(&st.config_path)
                .map_err(fdo::Error::Failed)?;
            st.config = new_cfg;
            st.threshold_charging = false;
            st.sync_and_apply(self.psy.as_ref());
        }

        self.emit_all_changed(&emitter).await;
        Ok(())
    }
}

impl ChargeInterface {
    async fn emit_all_changed(&self, emitter: &SignalEmitter<'_>) {
        let _ = self.mode_changed(emitter).await;
        let _ = self.start_threshold_changed(emitter).await;
        let _ = self.end_threshold_changed(emitter).await;
        let _ = self.battery_percent_changed(emitter).await;
        let _ = self.status_changed(emitter).await;
        let _ = self.voltage_mv_changed(emitter).await;
        let _ = self.current_ma_changed(emitter).await;
        let _ = self.power_mw_changed(emitter).await;
        let _ = self.adapter_online_changed(emitter).await;
        let _ = self.bypass_active_changed(emitter).await;
        let _ = self.last_error_changed(emitter).await;
    }
}

fn config_path_from_args() -> PathBuf {
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--config" {
            if let Some(p) = args.next() {
                return PathBuf::from(p);
            }
        }
    }
    if let Ok(p) = env::var("LENOVO_ELDEN_CHARGE_CONFIG") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    PathBuf::from(DEFAULT_CONFIG_PATH)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config_path = config_path_from_args();
    let config = match ChargeConfig::load_or_default(&config_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("lenovo-elden-chargerd: config error ({e}), using defaults");
            ChargeConfig::default()
        }
    };

    let psy = Arc::new(SysfsPowerSupply::default());
    let mut initial_state = DaemonState {
        config,
        config_path,
        snapshot: PowerSnapshot::default(),
        bypass_active: false,
        threshold_charging: false,
        sleeping: false,
        last_error: String::new(),
    };
    initial_state.sync_and_apply(psy.as_ref());

    let state = Arc::new(Mutex::new(initial_state));
    let conn = Connection::system().await?;
    let iface = ChargeInterface {
        state: Arc::clone(&state),
        psy: Arc::clone(&psy),
        conn: conn.clone(),
    };

    conn.object_server().at(OBJECT_PATH, iface).await?;
    conn.request_name(BUS_NAME).await?;

    // Watch systemd-logind PrepareForSleep(bool) with a delay inhibitor so
    // suspend waits until charge_behaviour is restored to auto.
    let sleep_conn = conn.clone();
    let sleep_state = Arc::clone(&state);
    let sleep_psy = Arc::clone(&psy);
    let sleep_task = tokio::spawn(async move {
        use zbus::export::ordered_stream::OrderedStreamExt;
        async fn acquire_sleep_lock(proxy: &Proxy<'_>) -> Option<zbus::zvariant::OwnedFd> {
            proxy
                .call(
                    "Inhibit",
                    &(
                        "sleep",
                        "lenovo-elden-chargerd",
                        "Restore charge_behaviour before suspend",
                        "delay",
                    ),
                )
                .await
                .ok()
        }

        let Ok(proxy) = Proxy::new(
            &sleep_conn,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )
        .await
        else {
            return;
        };
        let mut sleep_lock = acquire_sleep_lock(&proxy).await;
        let Ok(mut stream) = proxy.receive_signal("PrepareForSleep").await else {
            return;
        };
        while let Some(msg) = stream.next().await {
            if let Ok(going_to_sleep) = msg.body().deserialize::<bool>() {
                let changed = {
                    let mut st = sleep_state.lock().await;
                    st.sleeping = going_to_sleep;
                    st.sync_and_apply(sleep_psy.as_ref())
                };
                if changed {
                    if let Ok(iface_ref) = sleep_conn
                        .object_server()
                        .interface::<_, ChargeInterface>(OBJECT_PATH)
                        .await
                    {
                        let iface = iface_ref.get().await;
                        iface.emit_all_changed(iface_ref.signal_emitter()).await;
                    }
                }
                if going_to_sleep {
                    sleep_lock = None;
                } else {
                    sleep_lock = acquire_sleep_lock(&proxy).await;
                }
            }
        }
        drop(sleep_lock);
    });

    // Periodic sysfs evaluation + D-Bus property update loop.
    let poll_conn = conn.clone();
    let poll_state = Arc::clone(&state);
    let poll_psy = Arc::clone(&psy);
    let poll_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        loop {
            interval.tick().await;
            let changed = {
                let mut st = poll_state.lock().await;
                st.sync_and_apply(poll_psy.as_ref())
            };
            if changed {
                if let Ok(iface_ref) = poll_conn
                    .object_server()
                    .interface::<_, ChargeInterface>(OBJECT_PATH)
                    .await
                {
                    let iface = iface_ref.get().await;
                    iface.emit_all_changed(iface_ref.signal_emitter()).await;
                }
            }
        }
    });

    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = sigterm.recv() => {}
    }

    poll_task.abort();
    sleep_task.abort();
    let _ = psy.set_behaviour(ChargeBehaviour::Auto);
    Ok(())
}
