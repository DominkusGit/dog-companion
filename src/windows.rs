use dbus::{
    blocking::LocalConnection,
    channel::{MatchingReceiver, Sender},
    message::MatchRule,
};
use rustix::event::{EventfdFlags, eventfd};
use std::{
    error::Error,
    fs::{self, File},
    io::{self, Write},
    os::fd::OwnedFd,
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    thread,
    time::Duration,
};

const SCRIPTING: &str = "org.kde.kwin.Scripting";
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub struct Window {
    pub output: String,
    pub id: String,
    pub left: i32,
    pub top: i32,
    pub width: i32,
}

pub struct Tracker {
    updates: Receiver<Option<Window>>,
    pub wake: Arc<OwnedFd>,
    stop: mpsc::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Tracker {
    pub fn start() -> io::Result<Self> {
        let wake = Arc::new(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?);
        let worker_wake = Arc::clone(&wake);
        let (send, updates) = mpsc::channel();
        let (stop, done) = mpsc::channel();
        let worker = thread::spawn(move || {
            if let Err(error) = track(send, done, worker_wake) {
                eprintln!("dog-companion: window tracking unavailable: {error}");
            }
        });
        Ok(Self {
            updates,
            wake,
            stop,
            worker: Some(worker),
        })
    }
    pub fn latest(&self) -> Option<Option<Window>> {
        // Clear pending wakes before draining updates so a concurrent send can wake us again.
        let _ = rustix::io::read(&*self.wake, &mut [0u8; 8]);
        self.updates.try_iter().last()
    }
}

impl Drop for Tracker {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn track(
    send: mpsc::Sender<Option<Window>>,
    done: Receiver<()>,
    wake: Arc<OwnedFd>,
) -> Result<(), Box<dyn Error>> {
    let bus = LocalConnection::new_session()?;
    let daemon = bus.with_proxy("org.freedesktop.DBus", "/org/freedesktop/DBus", TIMEOUT);
    let (owner,): (String,) =
        daemon.method_call("org.freedesktop.DBus", "GetNameOwner", ("org.kde.KWin",))?;
    let mut rule = MatchRule::new_method_call();
    rule.sender = Some(owner.into());
    rule.path = Some("/Dog".into());
    rule.interface = Some("org.dogcompanion.Windows".into());
    rule.member = Some("Update".into());
    bus.start_receive(
        rule,
        Box::new(move |message, bus| {
            if let Ok((output, id, geometry)) = message.read3::<String, String, String>() {
                let mut values = geometry.split(',').map(str::parse::<i32>);
                let window = match (values.next(), values.next(), values.next()) {
                    (Some(Ok(left)), Some(Ok(top)), Some(Ok(width))) => Some(Window {
                        output,
                        id,
                        left,
                        top,
                        width,
                    }),
                    _ => None,
                };
                if send.send(window).is_ok() {
                    let _ = rustix::io::write(&*wake, &1u64.to_ne_bytes());
                }
            }
            let _ = bus.send(message.method_return());
            true
        }),
    );

    let scripting = bus.with_proxy("org.kde.KWin", "/Scripting", TIMEOUT);
    let name = format!("dog-companion-{}", std::process::id());
    let path = PathBuf::from(std::env::var("XDG_RUNTIME_DIR")?).join(format!("{name}.js"));
    let mut file = File::create_new(&path)?;
    let result = (|| -> Result<(), Box<dyn Error>> {
        file.write_all(
            include_str!("windows.js")
                .replace("DOG_BUS", &bus.unique_name())
                .as_bytes(),
        )?;
        let (id,): (i32,) =
            scripting.method_call(SCRIPTING, "loadScript", (path.to_str().unwrap(), &name))?;
        if id < 0 {
            return Err("KWin rejected the window script".into());
        }
        let script = bus.with_proxy("org.kde.KWin", format!("/Scripting/Script{id}"), TIMEOUT);
        let run = script.method_call::<(), _, _, _>("org.kde.kwin.Script", "run", ());
        let tracking = run.and_then(|()| {
            while matches!(done.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                bus.process(Duration::from_millis(100))?;
            }
            Ok(())
        });
        let _: (bool,) = scripting.method_call(SCRIPTING, "unloadScript", (&name,))?;
        tracking?;
        Ok(())
    })();
    let _ = fs::remove_file(path);
    result
}

impl Window {
    pub fn ledge(&self, limits: crate::Position) -> Option<crate::Ledge> {
        use crate::{BOX, DOG_X, HEIGHT};
        let left = self.left.checked_sub(DOG_X as i32)?;
        let right = left
            .checked_add(self.width)?
            .checked_sub(BOX as i32)?
            .min(limits.x);
        let y = self.top.checked_sub(HEIGHT as i32)?;
        let left = left.max(0);
        (left <= right && (0..limits.y).contains(&y)).then_some(crate::Ledge { left, right, y })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires an active KWin session"]
    fn kwin_reports_geometry() {
        let tracker = Tracker::start().unwrap();
        let mut fds = [rustix::event::PollFd::new(
            &*tracker.wake,
            rustix::event::PollFlags::IN,
        )];
        let timeout = rustix::event::Timespec {
            tv_sec: 4,
            tv_nsec: 0,
        };
        assert_eq!(rustix::event::poll(&mut fds, Some(&timeout)).unwrap(), 1);
        let update = tracker.latest().unwrap();
        tracker
            .updates
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        if let Some(window) = update {
            assert!(!window.output.is_empty());
            assert!(!window.id.is_empty());
            assert!(window.width > 0);
        }
    }
}
