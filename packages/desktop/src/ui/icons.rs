use rune::Icon;

pub static LOGO: Icon = Icon::svg("dux", include_str!("../../../../assets/icon.svg"));

const fn line(name: &'static str, body: &'static str) -> Icon {
    Icon {
        name,
        view: 24.0,
        body,
    }
}

pub static SEARCH: Icon = line(
    "search",
    r#"<circle cx="10.5" cy="10.5" r="7" stroke="currentColor" stroke-width="1.7"/><path d="m16 16 5 5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
);
pub static SIDEBAR_TOGGLE: Icon = line(
    "sidebar",
    r#"<rect x="2.5" y="4" width="19" height="16" rx="3.5" stroke="currentColor" stroke-width="1.5"/><path d="M9 4v16" stroke="currentColor" stroke-width="1.5"/>"#,
);
pub static EXPAND: Icon = line(
    "expand",
    r#"<path d="M4 10V4h6m4 16h6v-6M4 4l6 6m4 4 6 6" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static RESTORE: Icon = line(
    "restore",
    r#"<path d="M10 4v6H4m16 4h-6v6M4 4l6 6m4 4 6 6" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static WORK: Icon = line(
    "work",
    r#"<rect x="2.5" y="4" width="19" height="16" rx="3.5" stroke="currentColor" stroke-width="1.5"/><path d="M15 4v16" stroke="currentColor" stroke-width="1.5"/>"#,
);
pub static CLOSE: Icon = line(
    "close",
    r#"<path d="M6 6l12 12M6 18 18 6" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
);
pub static SEND: Icon = line(
    "send",
    r#"<path d="M12 20V4m-7 7 7-7 7 7" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static CHECK: Icon = line(
    "check",
    r#"<path d="m5 12 4 4 10-10" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static CONNECTOR: Icon = line(
    "reply-connector",
    r#"<path d="M21 2h-5Q5 2 5 13v9" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
);
pub static REPLY: Icon = line(
    "reply",
    r#"<path d="M10 5 3 11l7 6v-4c6 0 9 2 11 6 0-8-4-10-11-10Z" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>"#,
);

pub static BACK: Icon = line(
    "back",
    r#"<path d="M15 5l-7 7 7 7" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static CHEVRON: Icon = line(
    "chevron",
    r#"<path d="m6 9 6 6 6-6" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static LAYERS: Icon = line(
    "layers",
    r#"<path d="m12 3 10 5-10 5L2 8l10-5ZM2 12l10 5 10-5M2 16l10 5 10-5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static PLUS: Icon = line(
    "plus",
    r#"<path d="M12 4v16M4 12h16" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#,
);
pub static REVIEW: Icon = line(
    "review",
    r#"<circle cx="12" cy="12" r="9" stroke="currentColor" stroke-width="1.7"/><path d="M12 7v6M12 16v.2" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
);
pub static DONE: Icon = line(
    "done",
    r#"<circle cx="12" cy="12" r="9" stroke="currentColor" stroke-width="1.7"/><path d="m8 12 3 3 5-6" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static STOP: Icon = line(
    "stop",
    r#"<rect x="5" y="5" width="14" height="14" rx="3.5" fill="currentColor"/>"#,
);
pub static STOPPED: Icon = line(
    "stopped",
    r#"<circle cx="12" cy="12" r="9" stroke="currentColor" stroke-width="1.7"/><path d="M8 12h8" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
);
pub static HASH: Icon = line(
    "hash",
    r#"<path d="M10 3 6 21M18 3l-4 18M4 9h17M3 15h17" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
);
pub static SELECT: Icon = line(
    "select",
    r#"<path d="M8 9l4-4 4 4M8 15l4 4 4-4" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static TOPIC: Icon = line(
    "topic",
    r#"<path d="M3 11a9 8.5 0 1 1 5 7.6L3 20l1.2-4.9A8 8 0 0 1 3 11Z" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/>"#,
);
/// An arc for work in progress. The view turns it.
pub static RING: Icon = line(
    "ring",
    r#"<circle cx="12" cy="12" r="9" stroke="currentColor" stroke-opacity="0.22" stroke-width="2"/><path d="M12 3a9 9 0 0 1 9 9" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"/>"#,
);
pub static PENDING: Icon = line(
    "pending",
    r#"<circle cx="12" cy="12" r="9" stroke="currentColor" stroke-width="1.7" stroke-dasharray="2.6 3.05"/>"#,
);
pub static GEAR: Icon = line(
    "gear",
    r#"<path d="M4 7h9M19 7h1M4 17h1M11 17h9" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/><circle cx="16" cy="7" r="2.6" stroke="currentColor" stroke-width="1.7"/><circle cx="8" cy="17" r="2.6" stroke="currentColor" stroke-width="1.7"/>"#,
);
pub static FOLDER: Icon = line(
    "folder",
    r#"<path d="M3 7.5A2.5 2.5 0 0 1 5.500 5h3.600l2.200 2.500h7.200A2.500 2.500 0 0 1 21 10v6.500a2.500 2.500 0 0 1-2.500 2.500h-13A2.500 2.500 0 0 1 3 16.500Z" stroke="currentColor" stroke-width="1.600" stroke-linejoin="round"/>"#,
);
pub static FLOW: Icon = line(
    "flow",
    r#"<g stroke="currentColor" stroke-width="1.7"><circle cx="5" cy="12" r="2.6"/><circle cx="19" cy="5.5" r="2.6"/><circle cx="19" cy="18.5" r="2.6"/><path d="M7.6 12H12V5.5h4.4M12 12v6.500h4.400"/></g>"#,
);
pub static CLOCK: Icon = line(
    "clock",
    r#"<circle cx="12" cy="12" r="9" stroke="currentColor" stroke-width="1.7"/><path d="M12 7v5l3.200 2" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static BOLT: Icon = line(
    "bolt",
    r#"<path d="M13.500 3 5.500 13.500H12L10.500 21l8-10.500H12Z" stroke="currentColor" stroke-width="1.700" stroke-linejoin="round"/>"#,
);
pub static CODE: Icon = line(
    "code",
    r#"<path d="m8 6.500-5.500 5.500L8 17.500m8-11 5.500 5.500-5.500 5.500" stroke="currentColor" stroke-width="1.700" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static BOOK: Icon = line(
    "book",
    r#"<path d="M5 18V5.500A2 2 0 0 1 7 3.500h12v17H7.500A2.500 2.500 0 0 1 5 18Zm0 0a2.500 2.500 0 0 1 2.500-2.500H19" stroke="currentColor" stroke-width="1.700" stroke-linejoin="round"/>"#,
);
pub static UP: Icon = line(
    "up",
    r#"<path d="M9 5 4.500 9.500 9 14M5 9.500h9a5.500 5.500 0 0 1 5.500 5.500v4" stroke="currentColor" stroke-width="1.700" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static HOME: Icon = line(
    "home",
    r#"<path d="M3.500 11 12 3.500 20.500 11M5.500 9.500V20h13V9.500" stroke="currentColor" stroke-width="1.700" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
pub static BELL: Icon = line(
    "bell",
    r#"<path d="M6 16.500V11a6 6 0 0 1 12 0v5.500l1.500 1.500h-15ZM10 21h4" stroke="currentColor" stroke-width="1.700" stroke-linecap="round" stroke-linejoin="round"/>"#,
);
