//! A paired phone's view of the simulators (`browser/remote.rs` serves it): a list, the screen
//! as pictures, and touches and buttons while the person has taken control. The phone speaks to
//! this and never to the helper, which has no sign-in of its own and stays on loopback.
//!
//! The person comes first: taking control writes a marker (`lease::person_take`) that an
//! agent's driving tools meet as a refusal until twenty seconds after the last touch, so a
//! finger and an agent never take turns mid-gesture. Looking needs nothing.
use super::{
    ctl::{Ctl, Device},
    helper::{Info, ServeSim},
    lease, net,
};
use crate::config::SimulatorConfig;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

/// A reader goes when nobody has asked for a picture this long.
const IDLE: Duration = Duration::from_secs(10);
const BUTTONS: &[&str] = &[
    "home",
    "power",
    "volume-up",
    "volume-down",
    "action",
    "side-button",
];

#[derive(Default)]
struct Latest {
    seq: u64,
    jpeg: Vec<u8>,
    asked: Option<Instant>,
    ended: Option<String>,
}

struct Mirror {
    latest: Mutex<Latest>,
    changed: Condvar,
}

pub struct Bridge {
    data: PathBuf,
    config: SimulatorConfig,
    mirrors: Mutex<HashMap<String, Arc<Mirror>>>,
    sockets: Mutex<HashMap<String, net::Socket>>,
}

impl Bridge {
    /// `OROCHI_SERVE_SIM` names serve-sim where the broker has no configuration of its own to
    /// read; otherwise the one `orochi setup` installed is used.
    pub fn new(data: &std::path::Path) -> Arc<Self> {
        let config = SimulatorConfig {
            serve_sim: std::env::var_os("OROCHI_SERVE_SIM").map(PathBuf::from),
            ..SimulatorConfig::default()
        };
        Arc::new(Self {
            data: data.to_path_buf(),
            config,
            mirrors: Mutex::default(),
            sockets: Mutex::default(),
        })
    }

    fn serve(&self) -> Result<ServeSim> {
        let script = super::find_serve_sim(&self.config, &self.data)
            .context("serve-sim is not installed; run `orochi setup` on the computer")?;
        let path = crate::setup::search_path(Some(&self.data));
        Ok(ServeSim {
            node: crate::discovery::find_in("node", &path),
            script,
            path,
        })
    }

    fn booted(&self, udid: &str) -> Result<Device> {
        let devices = Ctl::new(self.config.xcrun.as_deref()).devices()?;
        let device = devices
            .into_iter()
            .find(|d| d.udid == udid)
            .context("no such simulator")?;
        if !device.booted() {
            bail!("{} is not booted", device.name);
        }
        Ok(device)
    }

    pub fn list(&self, phone: &str) -> Result<Value> {
        let devices = Ctl::new(self.config.xcrun.as_deref()).devices()?;
        let booted: Vec<Value> = devices
            .iter()
            .filter(|d| d.booted())
            .map(|d| {
                json!({
                    "udid": d.udid, "name": d.name, "runtime": d.runtime,
                    "agent": lease::agent_driving(&self.data, &d.udid),
                    "person": lease::person_driving(&self.data, &d.udid).map(|who| who == phone),
                })
            })
            .collect();
        Ok(json!({"simulators": booted}))
    }

    fn info(&self, udid: &str) -> Result<Info> {
        self.booted(udid)?;
        Ok(self.serve()?.ensure(udid)?.0)
    }

    /// The newest picture when it is newer than `since`, waiting a moment for one.
    pub fn frame(self: &Arc<Self>, udid: &str, since: u64) -> Result<Option<(u64, Vec<u8>)>> {
        let mirror = self.mirror(udid)?;
        let mut latest = mirror.latest.lock().unwrap();
        latest.asked = Some(Instant::now());
        let deadline = Instant::now() + Duration::from_millis(1500);
        while latest.seq <= since && latest.ended.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            latest = mirror.changed.wait_timeout(latest, left).unwrap().0;
        }
        if let Some(why) = &latest.ended
            && latest.seq <= since
        {
            bail!("the screen stopped: {why}");
        }
        Ok(Some((latest.seq, latest.jpeg.clone())))
    }

    fn mirror(self: &Arc<Self>, udid: &str) -> Result<Arc<Mirror>> {
        {
            let mut all = self.mirrors.lock().unwrap();
            if let Some(mirror) = all.get(udid) {
                if mirror.latest.lock().unwrap().ended.is_none() {
                    return Ok(mirror.clone());
                }
                all.remove(udid);
            }
        }
        let url = self.info(udid)?.stream(udid);
        let stream = net::Mjpeg::open(&url, Duration::from_secs(10))?;
        let mirror = Arc::new(Mirror {
            latest: Mutex::new(Latest {
                asked: Some(Instant::now()),
                ..Latest::default()
            }),
            changed: Condvar::new(),
        });
        self.mirrors
            .lock()
            .unwrap()
            .insert(udid.to_owned(), mirror.clone());
        let (bridge, name, reading) = (self.clone(), udid.to_owned(), mirror.clone());
        std::thread::spawn(move || {
            let mut stream = stream;
            let why = loop {
                match stream.next_frame() {
                    Ok(jpeg) => {
                        let mut latest = reading.latest.lock().unwrap();
                        if latest.asked.is_none_or(|at| at.elapsed() > IDLE) {
                            break "nobody is looking".to_owned();
                        }
                        latest.seq += 1;
                        latest.jpeg = jpeg;
                        reading.changed.notify_all();
                    }
                    Err(error) => break format!("{error:#}"),
                }
            };
            reading.latest.lock().unwrap().ended = Some(why);
            reading.changed.notify_all();
            let mut all = bridge.mirrors.lock().unwrap();
            if all.get(&name).is_some_and(|m| Arc::ptr_eq(m, &reading)) {
                all.remove(&name);
            }
        });
        Ok(mirror)
    }

    /// The phone takes the simulator (`on`) or gives it back.
    pub fn control(&self, udid: &str, phone: &str, on: bool) -> Result<Value> {
        self.booted(udid)?;
        if on {
            lease::person_take(&self.data, udid, phone)?;
        } else {
            lease::person_release(&self.data, udid, phone);
            self.sockets.lock().unwrap().remove(udid);
        }
        Ok(json!({"control": on}))
    }

    fn holding(&self, udid: &str, phone: &str) -> Result<()> {
        match lease::person_driving(&self.data, udid) {
            Some(who) if who == phone => {
                lease::person_take(&self.data, udid, phone)?;
                Ok(())
            }
            Some(_) => bail!("another phone is controlling this simulator"),
            None => bail!("take control first"),
        }
    }

    /// One touch event at normalized (0..1) coordinates.
    pub fn touch(&self, udid: &str, phone: &str, phase: &str, x: f64, y: f64) -> Result<()> {
        if !matches!(phase, "begin" | "move" | "end") || !x.is_finite() || !y.is_finite() {
            bail!("a touch is begin, move or end at a point on the screen");
        }
        self.holding(udid, phone)?;
        let event = json!({"type": phase, "x": x.clamp(0.0, 1.0), "y": y.clamp(0.0, 1.0)});
        let mut sockets = self.sockets.lock().unwrap();
        for attempt in 0..2 {
            if !sockets.contains_key(udid) {
                let info = self.info(udid)?;
                sockets.insert(
                    udid.to_owned(),
                    net::Socket::open(&info.ws, Duration::from_secs(10))?,
                );
            }
            match sockets.get_mut(udid).expect("just opened").send(3, &event) {
                Ok(()) => return Ok(()),
                Err(error) if attempt == 1 => return Err(error),
                Err(_) => {
                    sockets.remove(udid);
                }
            }
        }
        Ok(())
    }

    pub fn button(&self, udid: &str, phone: &str, name: &str) -> Result<()> {
        if !BUTTONS.contains(&name) {
            bail!("button must be one of {}", BUTTONS.join(", "));
        }
        self.holding(udid, phone)?;
        self.info(udid)?;
        self.serve()?.button(udid, name)
    }
}

/// The picture's size is the phone's to read from the JPEG; this is the header that goes with
/// it.
pub fn frame_header(seq: u64) -> Value {
    json!({"seq": seq})
}
