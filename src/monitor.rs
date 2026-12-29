use crate::settings::{AlertSettings, Settings};
use dbus::{
    arg::PropMap,
    blocking::{Connection, stdintf::org_freedesktop_dbus::Properties},
};
use std::{
    fs,
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Default, PartialEq)]
pub struct Playback {
    pub playing: bool,
    pub paused: bool,
    pub title: Option<String>,
}

pub fn start_player_poll() -> Receiver<Playback> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bus = None;
        let mut previous = Playback::default();
        loop {
            let start = Instant::now();
            if bus
                .as_ref()
                .is_none_or(|bus: &Connection| !bus.channel().is_connected())
            {
                bus = Connection::new_session().ok();
            }
            let playback = bus
                .as_ref()
                .map_or_else(Playback::default, current_playback);
            if playback != previous {
                previous = playback;
                if sender.send(previous.clone()).is_err() {
                    break;
                }
            }
            thread::sleep(Duration::from_secs(2).saturating_sub(start.elapsed()));
        }
    });
    receiver
}

fn current_playback(bus: &Connection) -> Playback {
    const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
    const PLAYER_PATH: &str = "/org/mpris/MediaPlayer2";
    let deadline = Instant::now() + Duration::from_millis(1500);
    let daemon = bus.with_proxy(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        Duration::from_millis(200),
    );
    let Ok((mut names,)): Result<(Vec<String>,), _> =
        daemon.method_call("org.freedesktop.DBus", "ListNames", ())
    else {
        return Playback::default();
    };
    names.sort_unstable();
    let mut playback = Playback::default();
    let timeout = || {
        deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(150))
    };
    for name in names
        .iter()
        .filter(|name| name.starts_with("org.mpris.MediaPlayer2."))
    {
        let remaining = timeout();
        if remaining.is_zero() {
            break;
        }
        let player = bus.with_proxy(name.as_str(), PLAYER_PATH, remaining);
        match player.get::<String>(PLAYER, "PlaybackStatus").as_deref() {
            Ok("Playing") => playback.playing = true,
            Ok("Paused") => {
                playback.paused = true;
                continue;
            }
            _ => continue,
        }
        let remaining = timeout();
        if remaining.is_zero() {
            break;
        }
        let player = bus.with_proxy(name.as_str(), PLAYER_PATH, remaining);
        if let Ok(metadata) = player.get::<PropMap>(PLAYER, "Metadata")
            && let Some(title) = metadata
                .get("xesam:title")
                .and_then(|value| value.0.as_str())
            && !title.trim().is_empty()
        {
            playback.title = Some(title.split_whitespace().collect::<Vec<_>>().join(" "));
            break;
        }
    }
    playback
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Cpu {
    total: u64,
    idle: u64,
}

fn parse_cpu(stat: &str) -> Option<Cpu> {
    let mut fields = stat.lines().next()?.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let times: Vec<u64> = fields
        .take(8)
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    Some(Cpu {
        total: times
            .iter()
            .try_fold(0u64, |sum, &time| sum.checked_add(time))?,
        idle: times
            .get(3)?
            .checked_add(times.get(4).copied().unwrap_or(0))?,
    })
}

fn cpu_usage(previous: Cpu, current: Cpu) -> Option<f64> {
    let total = current.total.checked_sub(previous.total)?;
    let idle = current.idle.checked_sub(previous.idle)?;
    (total > 0 && idle <= total).then(|| (total - idle) as f64 * 100.0 / total as f64)
}

fn parse_ram(meminfo: &str) -> Option<f64> {
    let field = |key| -> Option<u64> {
        meminfo
            .lines()
            .find_map(|line| line.strip_prefix(key))?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    };
    let total = field("MemTotal:")?;
    let used = total.checked_sub(field("MemAvailable:")?)?;
    (total > 0).then_some(used as f64 * 100.0 / total as f64)
}

#[derive(Default)]
struct Alert {
    consecutive: u8,
    active: bool,
    above_high: bool,
}

impl Alert {
    fn sample(&mut self, value: Option<f64>, high: f64, low: f64) -> bool {
        self.above_high = value.is_some_and(|value| value >= high);
        if value.is_some_and(|value| value < low) {
            self.active = false;
        }
        if self.active || !self.above_high {
            self.consecutive = 0;
            return false;
        }
        self.consecutive += 1;
        if self.consecutive == 3 {
            self.active = true;
            return true;
        }
        false
    }
}

#[derive(Default)]
pub struct Monitor {
    previous: Option<Cpu>,
    cpu: Alert,
    ram: Alert,
    bubble: Option<(Instant, &'static str)>,
    settings: Settings,
}

impl Monitor {
    pub fn configure(&mut self, settings: &Settings) {
        if self.settings.cpu != settings.cpu {
            self.cpu = Alert::default();
            self.bubble = None;
        }
        if self.settings.ram != settings.ram {
            self.ram = Alert::default();
            self.bubble = None;
        }
        self.settings.cpu = settings.cpu;
        self.settings.ram = settings.ram;
    }

    pub fn poll(&mut self, now: Instant) {
        let current = fs::read_to_string("/proc/stat")
            .ok()
            .and_then(|stat| parse_cpu(&stat));
        let cpu = self
            .previous
            .zip(current)
            .and_then(|(previous, current)| cpu_usage(previous, current));
        self.previous = current;
        let ram = fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|info| parse_ram(&info));
        self.sample(now, cpu, ram);
    }

    fn sample(&mut self, now: Instant, cpu: Option<f64>, ram: Option<f64>) {
        let sample = |alert: &mut Alert, value, settings: AlertSettings| {
            settings.enabled
                && alert.sample(value, f64::from(settings.high), f64::from(settings.low))
        };
        let message = match (
            sample(&mut self.cpu, cpu, self.settings.cpu),
            sample(&mut self.ram, ram, self.settings.ram),
        ) {
            (true, true) => "CPU & RAM high!",
            (true, false) => "CPU usage high!",
            (false, true) => "RAM usage high!",
            (false, false) => return,
        };
        self.bubble = Some((now + Duration::from_secs(5), message));
    }

    pub fn message(&self, now: Instant) -> Option<&'static str> {
        self.bubble
            .filter(|(until, _)| now < *until)
            .map(|(_, text)| text)
    }

    pub fn stressed(&self) -> bool {
        [&self.cpu, &self.ram]
            .into_iter()
            .any(|alert| alert.active && alert.above_high)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn procfs_parsing() {
        let first = parse_cpu("cpu  10 0 10 60 20 0 0 0 5 0\ncpu0 0").unwrap();
        let second = parse_cpu("cpu  90 0 10 70 30 0 0 0 15 0").unwrap();
        assert_eq!(cpu_usage(first, second), Some(80.0));
        assert_eq!(cpu_usage(second, first), None);
        assert_eq!(cpu_usage(first, first), None);
        assert!(parse_cpu("cpu0 1 2 3 4").is_none());
        assert!(parse_cpu("cpu 1 2 ? 4").is_none());
        assert_eq!(
            parse_ram("MemTotal: 1000 kB\nMemFree: 1 kB\nMemAvailable: 100 kB"),
            Some(90.0)
        );
        assert_eq!(parse_ram("MemTotal: 1000 kB"), None);
    }

    #[test]
    fn alert_timing_and_rearming() {
        let start = Instant::now();
        let at = |second| start + Duration::from_secs(second);
        let mut monitor = Monitor::default();
        for second in 0..3 {
            monitor.sample(at(second), Some(85.0), Some(90.0));
            assert_eq!(monitor.message(at(second)).is_some(), second == 2);
            assert_eq!(monitor.stressed(), second == 2);
        }
        assert_eq!(monitor.message(at(6)), Some("CPU & RAM high!"));
        monitor.sample(at(7), Some(75.0), Some(80.0));
        assert_eq!(monitor.message(at(7)), None);
        assert!(!monitor.stressed());
        for second in 8..11 {
            monitor.sample(at(second), Some(100.0), Some(100.0));
        }
        assert_eq!(monitor.message(at(10)), None);
        monitor.sample(at(11), Some(74.0), Some(79.0));
        monitor.sample(at(12), Some(85.0), Some(90.0));
        monitor.sample(at(13), None, Some(89.0));
        for second in 14..17 {
            monitor.sample(at(second), Some(85.0), Some(89.0));
        }
        assert_eq!(monitor.message(at(16)), Some("CPU usage high!"));
        for second in 17..20 {
            monitor.sample(at(second), None, Some(90.0));
        }
        assert_eq!(monitor.message(at(19)), Some("RAM usage high!"));
    }
}
