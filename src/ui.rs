use crate::room::Room;
use axum::response::IntoResponse;
use bluth::{
    Element, Rendered,
    attr::{class, custom, value},
    el,
};

pub fn metadata(info: crate::ingest::Metadata) -> String {
    let duration = info.duration.filter(|s| s.is_finite() && *s > 0.).map(|s| {
        let seconds = s.round() as u64;
        format!("{}:{:02}", seconds / 60, seconds % 60)
    });
    let details = [info.extractor, info.uploader, duration]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(100).collect::<String>())
        .collect::<Vec<_>>()
        .join(" · ");
    Rendered(&(el::strong((), info.title), el::small((), details))).string()
}

fn asset(room: &Room, id: u64) -> Option<&crate::ingest::Asset> {
    room.catalog.assets.get(room.state.sources.get(&id)?)
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Collection {
    Library,
    Recent,
}

pub type Listings = Vec<(String, String)>;

impl Collection {
    pub fn entries(self, room: &Room) -> Listings {
        match self {
            Self::Library => room
                .catalog
                .library
                .files
                .iter()
                .map(|(id, path)| (id.clone(), crate::ingest::title(path)))
                .collect(),
            Self::Recent => room
                .state
                .history
                .iter()
                .rev()
                .map(|&id| {
                    let title = asset(room, id)
                        .map_or_else(|| format!("Test clip {id}"), |a| a.title.clone());
                    (id.to_string(), title)
                })
                .collect(),
        }
    }

    pub fn render(self, mut entries: Listings) -> String {
        let action = match self {
            Self::Library => {
                entries.sort_by_cached_key(|(_, title)| title.to_lowercase());
                "Add"
            }
            Self::Recent => "Restore",
        };
        let items = entries
            .into_iter()
            .map(|(id, title)| {
                let button = el::button(
                    (value(id), custom("aria-label", format!("{action} {title}"))),
                    action,
                );
                el::li((), (el::span((), title), button))
            })
            .collect::<Vec<_>>();
        Rendered(&items).string()
    }
}

fn details(asset: &crate::ingest::Asset) -> String {
    let mut parts = Vec::new();
    if asset.duration > 0 {
        parts.push(format!(
            "{}:{:02}",
            asset.duration / 60000,
            asset.duration / 1000 % 60
        ));
    }
    let stage = asset.stage();
    let ready = stage == "Ready";
    parts.push(match (&asset.error, asset.progress()) {
        (Some(error), _) => error.clone(),
        (_, Some((done, total))) if !ready => format!("{stage} ({done}/{total})"),
        _ => stage,
    });
    if asset.playable() {
        if !ready {
            parts.push("Playable".into());
        }
        if asset.on_demand() {
            parts.push("On demand".into());
        }
        let qualities = asset
            .tracks
            .iter()
            .filter(|t| t.height > 0)
            .map(|t| format!("{}p", t.height))
            .collect::<Vec<_>>();
        if !qualities.is_empty() {
            parts.push(qualities.join(", "));
        }
    }
    parts.join(" · ")
}

pub fn queue(room: &Room) -> String {
    let ids = &room.state.queue;
    let items = ids
        .iter()
        .enumerate()
        .map(|(i, &id)| {
            let entry = asset(room, id);
            let title = entry.map_or_else(|| format!("Test clip {id}"), |a| a.title.clone());
            let current = room.state.entry == Some(id);
            let mut hint = if current {
                String::from("Current · ")
            } else {
                String::new()
            };
            hint.push_str(&entry.map_or_else(|| "1:00".to_string(), details));
            let control = |label: &'static str,
                           action: &'static str,
                           disabled: bool,
                           before: Option<&u64>| {
                let name = if entry.is_some() {
                    title.clone()
                } else {
                    format!("test clip {id}")
                };
                el::button(
                    (
                        custom("aria-label", format!("{label} {name}")),
                        custom("data-action", action),
                        custom("data-unavailable", disabled.to_string()),
                        custom("data-before", before.map(u64::to_string)),
                    ),
                    label,
                )
            };
            el::li(
                (
                    class(entry.map(|_| "asset")),
                    custom("data-id", id.to_string()),
                    custom("aria-current", current.then_some("true")),
                ),
                (
                    el::span((), (title.clone(), el::small((), hint))),
                    entry
                        .is_some_and(|a| a.error.is_some())
                        .then(|| control("Retry", "retry", false, None)),
                    control(
                        if current { "Restart" } else { "Play" },
                        "play_entry",
                        false,
                        None,
                    ),
                    control("Up", "move", i == 0, i.checked_sub(1).map(|j| &ids[j])),
                    control("Down", "move", i + 1 == ids.len(), ids.get(i + 2)),
                    control("Remove", "remove", false, None),
                ),
            )
        })
        .collect::<Vec<_>>();
    Rendered(&items).string()
}

use bluth_ui::Button;

#[derive(Element)]
#[el(html, doctype, lang = "en")]
struct Page {
    #[el(head)]
    head: Head,
    #[el(body)]
    body: Body,
}

#[derive(Element)]
struct Head {
    #[el(meta, charset = "utf-8")]
    charset: (),
    #[el(
        meta,
        name = "viewport",
        content = "width=device-width, initial-scale=1"
    )]
    viewport: (),
    #[el(title)]
    title: &'static str,
    #[el(link, rel = "stylesheet", href = "/style.css")]
    style: (),
    #[el(script, type = "module", src = "/scripts/client.js")]
    script: (),
}

#[derive(Element)]
struct Body {
    #[el(main)]
    main: Layout,
}

#[derive(Element)]
struct Tools {
    #[el(
        button,
        id = "draw",
        bluth::attr::custom("aria-pressed", "false"),
        title = "Share your cursor and draw on the video"
    )]
    draw: &'static str,
    #[el(
        button,
        id = "keep",
        bluth::attr::custom("aria-pressed", "false"),
        title = "Keep new drawings until cleared or the clip changes",
        hidden = true
    )]
    keep: &'static str,
    #[el(
        input,
        type = "color",
        id = "ink-color",
        title = "Ink color",
        bluth::attr::custom("aria-label", "Ink color"),
        hidden = true
    )]
    color: (),
    #[el(button, id = "clear-mine", hidden = true)]
    mine: &'static str,
    #[el(button, id = "clear", hidden = true)]
    clear: &'static str,
    #[el(
        button,
        id = "toggle-queue",
        bluth::attr::custom("aria-controls", "playlist"),
        bluth::attr::custom("aria-expanded", "true")
    )]
    queue: &'static str,
    #[el(button, id = "logout", hidden = true)]
    logout: &'static str,
}

#[derive(Element)]
struct Layout {
    #[el(section)]
    player: Player,
    #[el(aside, id = "playlist")]
    queue: Queue,
}

#[derive(Element)]
struct Player {
    #[el(div, class = "stage")]
    stage: Stage,
    #[el(h2, id = "prompt")]
    prompt: &'static str,
    #[el(footer)]
    footer: Transport,
}

#[derive(Element)]
struct Transport {
    #[el(div, class = "row")]
    status: Status,
    #[el(
        input,
        id = "seek",
        type = "range",
        min = "0",
        step = "1",
        value = "0",
        bluth::attr::custom("aria-label", "Shared position")
    )]
    seek: (),
    #[el(div, id = "preview", hidden = true)]
    preview: (),
    #[el(div, class = "row controls")]
    controls: Controls,
    #[el(p, id = "pending", role = "status")]
    pending: (),
    #[el(div, id = "limit")]
    limit: Limit,
    #[el(div, id = "tools")]
    tools: Tools,
    #[el(p, id = "notice", role = "alert")]
    notice: (),
}

#[derive(Element)]
struct Stage {
    #[el(
        video,
        bluth::attr::custom("preload", "none"),
        bluth::attr::custom("playsinline", "")
    )]
    video: (),
    #[el(
        canvas,
        id = "ink",
        bluth::attr::custom("aria-label", "Shared video drawings")
    )]
    ink: (),
    #[el(span, id = "audio", hidden = true)]
    #[default("Audio only")]
    audio: &'static str,
}

#[derive(Element)]
struct Limit {
    #[el(label, for = "quality")]
    label: &'static str,
    #[el(select, id = "quality")]
    quality: Vec<Quality>,
    #[el(p, id = "estimate")]
    cost: (),
    #[el(p, id = "usage")]
    usage: (),
}

#[derive(Element)]
#[el(option)]
struct Quality {
    #[attr(value)]
    id: &'static str,
    #[el]
    label: &'static str,
}

#[derive(Element)]
struct Status {
    #[el(strong, id = "status", role = "status")]
    status: &'static str,
    #[el(
        input,
        id = "display-name",
        placeholder = "Your name",
        title = "Display name",
        autocomplete = "off",
        bluth::attr::custom("aria-label", "Display name"),
        bluth::attr::custom("autocorrect", "off"),
        bluth::attr::custom("autocapitalize", "off"),
        bluth::attr::custom("spellcheck", "false"),
        bluth::attr::custom("maxlength", "24")
    )]
    name: (),
    #[el(span, id = "presence")]
    presence: &'static str,
    #[el(time, id = "time")]
    time: (),
}

#[derive(Element)]
struct Controls {
    #[el]
    join: Button,
    #[el]
    play: Button,
    #[el(button, id = "skip")]
    skip: &'static str,
    #[el(button, id = "mute")]
    #[default("Unmute")]
    mute: &'static str,
    #[el(button, id = "leave")]
    #[default("Leave playback")]
    leave: &'static str,
    #[el(button, id = "continue")]
    #[default("Continue without waiting")]
    resume: &'static str,
}

#[derive(Element)]
struct Sources {
    #[el(label, for = "url")]
    label: &'static str,
    #[el(
        input,
        id = "url",
        type = "url",
        placeholder = "Paste a video link",
        autocomplete = "off",
        bluth::attr::custom("autocorrect", "off"),
        bluth::attr::custom("autocapitalize", "none"),
        bluth::attr::custom("spellcheck", "false"),
        required = true,
        bluth::attr::custom("data-1p-ignore", "true"),
        bluth::attr::custom("aria-label", "Playlist video link")
    )]
    url: (),
    #[el(button, id = "fetch", type = "submit")]
    fetch: &'static str,
    #[el(div, id = "metadata", role = "status")]
    metadata: (),
    #[el(button, id = "enqueue", type = "button", hidden = true)]
    submit: &'static str,
}

#[derive(Element)]
struct Browse {
    #[el(button, id = "library", bluth::attr::custom("aria-haspopup", "dialog"))]
    library: &'static str,
    #[el(button, id = "recent", bluth::attr::custom("aria-haspopup", "dialog"))]
    recent: &'static str,
}

#[derive(Element)]
struct Picker {
    #[el(h2, id = "picker-title")]
    title: (),
    #[el(button, id = "picker-close")]
    close: &'static str,
    #[el(
        input,
        id = "filter",
        type = "search",
        placeholder = "Search by title",
        bluth::attr::custom("aria-label", "Search by title")
    )]
    filter: (),
    #[el(p, id = "picker-status", role = "status")]
    status: (),
    #[el(ul, id = "choices")]
    choices: (),
}

#[derive(Element)]
struct Queue {
    #[el(h2, id = "heading")]
    title: &'static str,
    #[el(ol, id = "queue")]
    list: (),
    #[el(form, id = "sources", autocomplete = "off", hidden = true)]
    sources: Sources,
    #[el(div, class = "browse")]
    browse: Browse,
    #[el(
        dialog,
        id = "picker",
        bluth::attr::custom("aria-labelledby", "picker-title")
    )]
    picker: Picker,
    #[el]
    add: Button,
}

fn button(class: &'static str, label: &'static str) -> Button {
    Button {
        class,
        disabled: true,
        ..Button::new(label)
    }
}

#[derive(Element)]
#[el(html, doctype, lang = "en")]
struct Invitation {
    #[el(head)]
    head: InviteHead,
    #[el(body)]
    #[el(main)]
    main: Admission,
}

#[derive(Element)]
struct InviteHead {
    #[el(meta, charset = "utf-8")]
    charset: (),
    #[el(
        meta,
        name = "viewport",
        content = "width=device-width, initial-scale=1"
    )]
    viewport: (),
    #[el(title)]
    title: &'static str,
    #[el(link, rel = "stylesheet", href = "/invite.css")]
    css: (),
    #[el(script, type = "module", src = "/invite.js")]
    script: (),
}

#[derive(Element)]
struct Admission {
    #[el(h1)]
    title: &'static str,
    #[el(p, id = "message", role = "status")]
    message: &'static str,
    #[el]
    enter: Button,
}

pub async fn invite() -> impl IntoResponse {
    Invitation {
        head: InviteHead::new("Invitation · Watch Party"),
        main: Admission {
            title: "Watch Party",
            message: "You’re invited to a private room. Choose your data limit inside before any video loads.",
            enter: button("enter", "Enter room"),
        },
    }
}

pub async fn page() -> impl IntoResponse {
    let controls = Controls::new(
        button("join", "Join playback"),
        Button {
            title: Some("Space to play or pause · , and . to step"),
            ..button("play", "Play")
        },
        "Skip",
    );
    let player = Player {
        stage: Stage {
            video: (),
            ink: (),
            audio: "Audio only",
        },
        prompt: "Connecting…",
        footer: Transport {
            status: Status::new("Connecting…", "Connecting…"),
            controls,
            seek: (),
            preview: (),
            pending: (),
            limit: Limit {
                label: "Data limit",
                quality: [
                    ("audio", "Audio only"),
                    ("144", "Extreme saver · 144p"),
                    ("240", "Data saver · 240p"),
                    ("360", "Low · 360p"),
                    ("480", "Standard · 480p"),
                    ("720", "HD · 720p"),
                    ("1080", "Full HD · 1080p"),
                    ("auto", "Auto · no limit"),
                ]
                .into_iter()
                .map(|(id, label)| Quality { id, label })
                .collect(),
                cost: (),
                usage: (),
            },
            tools: Tools {
                draw: "Draw",
                keep: "Keep ink",
                color: (),
                mine: "Clear mine",
                clear: "Clear all",
                queue: "Playlist",
                logout: "Sign out",
            },
            notice: (),
        },
    };
    let queue = Queue {
        title: "Playlist",
        list: (),
        sources: Sources {
            label: "Add to playlist",
            url: (),
            fetch: "Fetch",
            metadata: (),
            submit: "Add to playlist",
        },
        browse: Browse {
            library: "Library",
            recent: "Recently removed",
        },
        picker: Picker {
            title: (),
            close: "Close",
            filter: (),
            status: (),
            choices: (),
        },
        add: Button {
            variant: bluth_ui::ButtonVariant::Outline,
            ..button("add", "Add test clip")
        },
    };
    Page {
        head: Head::new("Watch Party"),
        body: Body {
            main: Layout { player, queue },
        },
    }
}
