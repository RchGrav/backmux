//! Active NWS alerts for a point. An alert describes a hazard, not an observation.
use super::nws::{get, timestamp};
use serde_json::Value;

#[derive(Clone)]
struct Alert {
    id: String,
    event: String,
    severity: String,
    until: i64,
    emergency: bool,
    acknowledged: bool,
}

fn parse(p: &Value, now: i64) -> Option<Alert> {
    if p["status"] != "Actual"
        || !matches!(p["messageType"].as_str(), Some("Alert" | "Update"))
        || timestamp(&p["effective"])? > now
    {
        return None;
    }
    let mut until = timestamp(&p["expires"])?;
    if let Some(ends) = timestamp(&p["ends"]) {
        until = until.min(ends)
    }
    if now >= until {
        return None;
    }
    let severity = p["severity"].as_str()?;
    let event = p["event"].as_str()?;
    let urgent = matches!(p["urgency"].as_str(), Some("Immediate" | "Expected"));
    let emergency =
        urgent && (matches!(severity, "Extreme" | "Severe") || event.ends_with(" Warning"));
    Some(Alert {
        id: p["id"].as_str()?.into(),
        event: event.into(),
        severity: severity.into(),
        until,
        emergency,
        acknowledged: false,
    })
}

#[derive(Default)]
pub(super) struct Alerts {
    active: Vec<Alert>,
    available: bool,
}

impl Alerts {
    pub(super) fn fetch(token: &str, now: i64) -> Option<Self> {
        let v = get(&format!(
            "https://api.weather.gov/alerts/active?point={token}"
        ))?;
        Some(Self {
            available: true,
            active: v["features"]
                .as_array()?
                .iter()
                .filter_map(|v| parse(&v["properties"], now))
                .collect(),
        })
    }

    pub(super) fn refresh(&mut self, next: Option<Self>) {
        if let Some(mut next) = next {
            for a in &mut next.active {
                a.acknowledged = self
                    .active
                    .iter()
                    .any(|old| old.id == a.id && old.acknowledged);
            }
            *self = next;
        } else {
            self.available = false;
        }
    }

    pub(super) fn describe(&mut self, now: i64, info: &mut Details) {
        self.active.retain(|a| a.until > now);
        info.available = self.available as u8;
        info.count = self.active.len() as u32;
        if let Some(a) = self.active.iter().max_by_key(|a| {
            (
                a.emergency && !a.acknowledged,
                a.emergency,
                a.severity == "Extreme",
            )
        }) {
            info.alert = text(&format!("{} ({})", a.event, a.severity));
            info.until = a.until;
            info.emergency = a.emergency as u8;
            info.unread = (a.emergency && !a.acknowledged) as u8;
            info.id = text(&a.id);
        }
    }

    pub(super) fn acknowledge(&mut self, id: &str) {
        for a in &mut self.active {
            if a.id == id {
                a.acknowledged = true;
            }
        }
    }
}

#[repr(C)]
pub(super) struct Details {
    pub place: [u8; 96],
    pub conditions: [u8; 96],
    pub alert: [u8; 128],
    pub id: [u8; 256],
    pub until: i64,
    pub count: u32,
    pub available: u8,
    pub emergency: u8,
    pub unread: u8,
}

pub(super) fn text<const N: usize>(s: &str) -> [u8; N] {
    let mut bytes = [0; N];
    let mut i = 0;
    for c in s.chars().filter(|c| !c.is_control()) {
        if i + c.len_utf8() >= N {
            break;
        }
        i += c.encode_utf8(&mut bytes[i..]).len();
    }
    bytes
}

#[test]
fn updates_rearm_acknowledged_alerts_and_expiry_is_absolute() {
    let mut p = serde_json::json!({"status":"Actual","messageType":"Alert","severity":"Extreme",
        "urgency":"Immediate","event":"Tornado Warning","id":"one","effective":"2026-01-01T10:00:00Z",
        "expires":"2026-01-01T11:00:00Z","ends":"2026-01-01T10:30:00Z"});
    let t = timestamp(&p["effective"]).unwrap();
    let incoming = |p: &Value| {
        Some(Alerts {
            available: true,
            active: vec![parse(p, t).unwrap()],
        })
    };
    let mut a = Alerts::default();
    let check = |a: &mut Alerts, t, emergency, unread| {
        let mut d: Details = unsafe { std::mem::zeroed() };
        a.describe(t, &mut d);
        assert_eq!((d.emergency, d.unread), (emergency, unread));
    };
    a.refresh(incoming(&p));
    check(&mut a, t, 1, 1);
    a.acknowledge("one");
    a.refresh(incoming(&p));
    check(&mut a, t, 1, 0);
    p["id"] = "two".into();
    p["messageType"] = "Update".into();
    a.refresh(incoming(&p));
    a.refresh(None);
    check(&mut a, t + 60, 1, 1);
    check(&mut a, t + 1800, 0, 0);
    p["messageType"] = "Cancel".into();
    assert!(parse(&p, t).is_none());
    p["messageType"] = "Alert".into();
    p["status"] = "Test".into();
    assert!(parse(&p, t).is_none());
    p["status"] = "Actual".into();
    p["severity"] = "Moderate".into();
    p["event"] = "Wind Advisory".into();
    a.refresh(incoming(&p));
    check(&mut a, t, 0, 0);
}

#[repr(C)]
#[derive(PartialEq, Debug)]
enum Button {
    Hidden,
    Weather,
    Alert,
    Pulse,
    Acknowledged,
}

#[no_mangle]
extern "C" fn bm_weather_button(d: &Details, weather: bool, now_ms: i64) -> Button {
    match (d.emergency != 0, d.unread != 0) {
        (true, true) if now_ms / 1000 % 2 == 1 => Button::Pulse,
        (true, true) => Button::Alert,
        (true, false) => Button::Acknowledged,
        (false, _) if weather => Button::Weather,
        _ => Button::Hidden,
    }
}

#[test]
fn alert_button_survives_disabled_weather_until_expiry() {
    let mut d: Details = unsafe { std::mem::zeroed() };
    for on in [false, true] {
        let normal = if on { Button::Weather } else { Button::Hidden };
        assert_eq!(bm_weather_button(&d, on, 0), normal);
        d.emergency = 1;
        d.unread = 1;
        assert_eq!(bm_weather_button(&d, on, 0), Button::Alert);
        assert_eq!(bm_weather_button(&d, on, 1000), Button::Pulse);
        d.unread = 0;
        assert_eq!(bm_weather_button(&d, on, 1000), Button::Acknowledged);
        d.emergency = 0;
        assert_eq!(bm_weather_button(&d, on, 2000), normal);
    }
}
