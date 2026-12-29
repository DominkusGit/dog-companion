use dbus::{
    Message, Path,
    arg::{PropMap, RefArg, Variant},
    blocking::LocalConnection as Connection,
    channel::{MatchingReceiver, Sender},
    message::MatchRule,
};
use std::{
    cell::Cell,
    collections::HashMap,
    rc::Rc,
    sync::mpsc::{self, Receiver, Sender as Updates},
    thread,
    time::{Duration, Instant},
};

pub const ICON_NAME: &str = "animal-dog";

const ITEM: &str = "/StatusNotifierItem";
const MENU: &str = "/MenuBar";
const SNI: &str = "org.kde.StatusNotifierItem";
const DBMENU: &str = "com.canonical.dbusmenu";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";

#[derive(Clone, Copy)]
pub enum Action {
    Cpu,
    Ram,
    Music,
    Gravity,
    Settings,
    Exit,
}

type Checks = [bool; 4];
type Layout = (i32, PropMap, Vec<Variant<Box<dyn RefArg>>>);

pub fn start(checks: Checks) -> (Updates<Checks>, Receiver<Action>) {
    let (updates, incoming) = mpsc::channel();
    let (outgoing, actions) = mpsc::channel();
    thread::spawn(move || {
        if let Err(error) = serve(checks, incoming, outgoing) {
            eprintln!("dog-companion tray: {error}");
        }
    });
    (updates, actions)
}

fn serve(
    checks: Checks,
    incoming: Receiver<Checks>,
    actions: Updates<Action>,
) -> Result<(), dbus::Error> {
    let bus = Connection::new_session()?;
    let state = Rc::new(Cell::new((1u32, checks)));
    let mut rule = MatchRule::new_method_call();
    rule.path = Some(ITEM.into());
    let item_actions = actions.clone();
    let pixmap = [icon()];
    bus.start_receive(
        rule,
        Box::new(move |message, bus| {
            let reply = item_reply(&message, &item_actions, &pixmap);
            let _ = bus.send(reply);
            true
        }),
    );

    let mut rule = MatchRule::new_method_call();
    rule.path = Some(MENU.into());
    let menu_state = Rc::clone(&state);
    bus.start_receive(
        rule,
        Box::new(move |message, bus| {
            let (revision, checks) = menu_state.get();
            let reply = menu_reply(&message, revision, checks, &actions);
            let _ = bus.send(reply);
            true
        }),
    );

    let mut check_watcher = Instant::now();
    let mut registered = None;
    loop {
        if Instant::now() >= check_watcher {
            check_watcher = Instant::now() + Duration::from_secs(2);
            let daemon = bus.with_proxy(
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                Duration::from_millis(250),
            );
            let owner: Result<(String,), _> =
                daemon.method_call("org.freedesktop.DBus", "GetNameOwner", (WATCHER,));
            let owner = owner.ok().map(|(owner,)| owner);
            if owner != registered {
                registered = owner.filter(|owner| {
                    let watcher =
                        bus.with_proxy(owner, "/StatusNotifierWatcher", Duration::from_millis(250));
                    watcher
                        .method_call::<(), _, _, _>(WATCHER, "RegisterStatusNotifierItem", (ITEM,))
                        .is_ok()
                });
            }
        }
        let (revision, checks) = state.get();
        if let Some(update) = incoming.try_iter().last()
            && update != checks
        {
            let revision = revision.wrapping_add(1);
            state.set((revision, update));
            let signal = Message::new_signal(MENU, DBMENU, "LayoutUpdated")
                .unwrap()
                .append2(revision, 0i32);
            let _ = bus.send(signal);
        }
        bus.process(Duration::from_millis(100))?;
    }
}

fn property(value: impl RefArg + 'static) -> Variant<Box<dyn RefArg>> {
    Variant(Box::new(value))
}

fn properties(message: &Message, iface: &str, mut values: PropMap) -> Option<Message> {
    let member = message.member()?;
    match &*member {
        "GetAll" if message.read1::<&str>().ok()? == iface => {
            Some(message.method_return().append1(values))
        }
        "Get" => {
            let (requested, name) = message.read2::<&str, &str>().ok()?;
            if requested != iface {
                return None;
            }
            Some(message.method_return().append1(values.remove(name)?))
        }
        _ => None,
    }
}

fn item_reply(
    message: &Message,
    actions: &Updates<Action>,
    pixmap: &[(i32, i32, Vec<u8>)],
) -> Message {
    let interface = message.interface();
    let member = message.member();
    match (
        interface.as_deref().unwrap_or(""),
        member.as_deref().unwrap_or(""),
    ) {
        (PROPERTIES, "Get" | "GetAll") => {
            let values = HashMap::from([
                ("Category".into(), property("ApplicationStatus".to_owned())),
                ("Id".into(), property("dog-companion".to_owned())),
                ("Title".into(), property("Dog Companion".to_owned())),
                ("Status".into(), property("Active".to_owned())),
                ("WindowId".into(), property(0u32)),
                ("IconName".into(), property(ICON_NAME.to_owned())),
                ("IconPixmap".into(), property(pixmap.to_vec())),
                ("ItemIsMenu".into(), property(true)),
                ("Menu".into(), property(Path::from(MENU))),
            ]);
            properties(message, SNI, values).unwrap_or_else(|| unknown(message))
        }
        (SNI, "Activate") => {
            let _ = actions.send(Action::Settings);
            message.method_return()
        }
        (SNI, "ContextMenu" | "SecondaryActivate" | "Scroll") => message.method_return(),
        _ => unknown(message),
    }
}

pub fn icon() -> (i32, i32, Vec<u8>) {
    let pack = crate::sprites::bundled();
    let frame = &pack[crate::sprites::IDLE][0];
    let size = crate::sprites::BOX;
    let data = frame
        .iter()
        .flat_map(|&[r, g, b, a]| [a, r, g, b])
        .collect();
    (size as i32, size as i32, data)
}

fn item_properties(id: i32, checks: Checks, names: &[String]) -> PropMap {
    let mut props = PropMap::new();
    if (1..=6).contains(&id) {
        let label = [
            "CPU alerts",
            "RAM alerts",
            "Music bubble",
            "Gravity",
            "Settings...",
            "Exit",
        ];
        props.insert("label".into(), property(label[id as usize - 1].to_owned()));
        if let Some(checked) = checks.get(id as usize - 1) {
            props.insert("toggle-type".into(), property("checkmark".to_owned()));
            props.insert("toggle-state".into(), property(i32::from(*checked)));
        }
    } else if id == 0 {
        props.insert("children-display".into(), property("submenu".to_owned()));
    }
    if !names.is_empty() {
        props.retain(|name, _| names.contains(name));
    }
    props
}

fn layout(id: i32, depth: i32, checks: Checks, names: &[String]) -> Layout {
    let children = if id == 0 && depth != 0 {
        (1..=6)
            .map(|child| property(layout(child, 0, checks, names)))
            .collect()
    } else {
        Vec::new()
    };
    (id, item_properties(id, checks, names), children)
}

fn dispatch_event(id: i32, event: &str, actions: &Updates<Action>) {
    if event == "clicked" && (1..=6).contains(&id) {
        let action = [
            Action::Cpu,
            Action::Ram,
            Action::Music,
            Action::Gravity,
            Action::Settings,
            Action::Exit,
        ];
        let _ = actions.send(action[id as usize - 1]);
    }
}

fn menu_reply(
    message: &Message,
    revision: u32,
    checks: Checks,
    actions: &Updates<Action>,
) -> Message {
    let reply = message.method_return();
    let interface = message.interface();
    let member = message.member();
    match (
        interface.as_deref().unwrap_or(""),
        member.as_deref().unwrap_or(""),
    ) {
        (PROPERTIES, "Get" | "GetAll") => properties(
            message,
            DBMENU,
            HashMap::from([
                ("Version".into(), property(3u32)),
                ("TextDirection".into(), property("ltr".to_owned())),
                ("Status".into(), property("normal".to_owned())),
                ("IconThemePath".into(), property(Vec::<String>::new())),
            ]),
        )
        .unwrap_or_else(|| unknown(message)),
        (DBMENU, "GetLayout") => {
            if let Ok((id, depth, names)) = message.read3::<i32, i32, Vec<String>>()
                && (0..=5).contains(&id)
            {
                return reply.append2(revision, layout(id, depth, checks, &names));
            }
            unknown(message)
        }
        (DBMENU, "GetGroupProperties") => {
            if let Ok((mut ids, names)) = message.read2::<Vec<i32>, Vec<String>>() {
                if ids.is_empty() {
                    ids.extend(0..=5);
                }
                return reply.append1(
                    ids.into_iter()
                        .filter(|id| (0..=5).contains(id))
                        .map(|id| (id, item_properties(id, checks, &names)))
                        .collect::<Vec<_>>(),
                );
            }
            unknown(message)
        }
        (DBMENU, "GetProperty") => {
            if let Ok((id, name)) = message.read2::<i32, &str>()
                && let Some(value) = item_properties(id, checks, &[]).remove(name)
            {
                return reply.append1(value);
            }
            unknown(message)
        }
        (DBMENU, "Event") => {
            if let Ok((id, event)) = message.read2::<i32, &str>() {
                dispatch_event(id, event, actions);
            }
            reply
        }
        (DBMENU, "EventGroup") => {
            type Event = (i32, String, Variant<Box<dyn RefArg>>, u32);
            if let Ok(events) = message.read1::<Vec<Event>>() {
                for (id, event, _, _) in events {
                    dispatch_event(id, &event, actions);
                }
            }
            reply.append1(Vec::<i32>::new())
        }
        (DBMENU, "AboutToShow") => reply.append1(false),
        (DBMENU, "AboutToShowGroup") => reply.append2(Vec::<i32>::new(), Vec::<i32>::new()),
        _ => unknown(message),
    }
}

fn unknown(message: &Message) -> Message {
    message.error(
        &"org.freedesktop.DBus.Error.UnknownMethod".into(),
        c"Unknown method or property",
    )
}
