use crate::room::Room;
use axum::response::IntoResponse;
use bluth::{
    Element, Rendered,
    attr::{class, custom, value},
    el,
};

fn asset(room: &Room, id: u64) -> Option<&crate::ingest::Asset> {
    room.catalog.assets.get(room.state.sources.get(&id)?)
}

pub fn sources(room: &Room) -> String {
    let library = &room.catalog.library;
    let mut options = library
        .files
        .iter()
        .map(|(id, path)| el::option(value(id.clone()), crate::ingest::title(path)))
        .collect::<Vec<_>>();
    if library.downloads {
        options.push(el::option(
            value("remote".to_owned()),
            "Public video link".to_owned(),
        ));
    }
    for &id in room.state.history.iter().rev().take(12) {
        let title = asset(room, id).map_or_else(|| format!("Test clip {id}"), |a| a.title.clone());
        options.push(el::option(
            value(format!("recent:{id}")),
            format!("Recently removed · {title}"),
        ));
    }
    Rendered(&options).string()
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
    #[el(header)]
    header: Header,
    #[el(main)]
    main: Layout,
}

#[derive(Element)]
struct Header {
    #[el(h1)]
    title: &'static str,
    #[el(span, id = "presence")]
    presence: &'static str,
    #[el(div, id = "tools", hidden = true)]
    tools: Tools,
    #[el(button, id = "logout", hidden = true)]
    #[default("Sign out")]
    logout: &'static str,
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
    #[el(button, id = "clear", hidden = true)]
    clear: &'static str,
    #[el(
        button,
        id = "toggle-queue",
        bluth::attr::custom("aria-controls", "playlist"),
        bluth::attr::custom("aria-expanded", "false")
    )]
    queue: &'static str,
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
        step = "10",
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
    #[el(div, id = "settings")]
    settings: (),
    #[el(div, id = "preview-option", hidden = true)]
    preview_option: PreviewOption,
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
    #[el(div, id = "gate")]
    gate: Gate,
}

#[derive(Element)]
struct Gate {
    #[el(h2, id = "prompt")]
    prompt: &'static str,
    #[el(div, id = "limit")]
    limit: Limit,
    #[el]
    join: Button,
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
    #[el(time, id = "time")]
    time: (),
}

#[derive(Element)]
struct Controls {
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
struct PreviewOption {
    #[el(input, type = "checkbox", id = "previews")]
    input: (),
    #[el(label, for = "previews")]
    label: &'static str,
}

#[derive(Element)]
struct Sources {
    #[el(label, for = "source")]
    label: &'static str,
    #[el(select, id = "source")]
    source: (),
    #[el(
        input,
        id = "url",
        type = "url",
        placeholder = "YouTube, X, TikTok or other video URL",
        hidden = true,
        bluth::attr::custom("aria-label", "Public video URL (no login required)")
    )]
    url: (),
    #[el(button, id = "enqueue", type = "submit")]
    submit: &'static str,
}

#[derive(Element)]
struct Queue {
    #[el(h2, id = "heading")]
    title: &'static str,
    #[el(ol, id = "queue")]
    list: (),
    #[el(form, id = "sources", hidden = true)]
    sources: Sources,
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
    let gate = Gate {
        prompt: "Join playback",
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
        join: button("join", "Join playback"),
    };
    let controls = Controls::new(button("play", "Play"), "Skip");
    let player = Player {
        stage: Stage::new(gate),
        footer: Transport {
            status: Status::new("Connecting…"),
            controls,
            seek: (),
            preview: (),
            preview_option: PreviewOption::new("Show previews while scrubbing"),
            pending: (),
            settings: (),
            notice: (),
        },
    };
    let queue = Queue {
        title: "Queue",
        list: (),
        sources: Sources {
            label: "Add to queue",
            source: (),
            url: (),
            submit: "Add",
        },
        add: button("add", "Add test clip"),
    };
    Page {
        head: Head::new("Watch Party"),
        body: Body {
            header: Header {
                title: "Watch Party",
                presence: "Connecting…",
                tools: Tools {
                    draw: "Draw",
                    keep: "Keep ink",
                    clear: "Clear all",
                    queue: "Queue",
                },
                logout: "Sign out",
            },
            main: Layout { player, queue },
        },
    }
}
