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
        if asset.audio_only() {
            parts.push("Audio only".into());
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
            let duration = entry.map_or_else(
                || "1:00".into(),
                |a| {
                    if a.duration == 0 {
                        "—".into()
                    } else {
                        format!("{}:{:02}", a.duration / 60000, a.duration / 1000 % 60)
                    }
                },
            );
            let hint = entry.map(details);
            let control = |label: &'static str,
                           path: &'static str,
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
                        custom("title", label),
                        custom("data-action", action),
                        custom("data-unavailable", disabled.to_string()),
                        custom("data-before", before.map(u64::to_string)),
                    ),
                    (
                        if action == "play_entry" {
                            let url = match entry {
                                Some(a) => a
                                    .digest
                                    .as_ref()
                                    .filter(|_| !a.audio_only())
                                    .map(|_| format!("/thumbnail/{id}")),
                                None => Some("/fixture.jpg".into()),
                            };
                            url.map(|url| {
                                el::img((
                                    custom("src", url),
                                    custom("alt", ""),
                                    custom("loading", "lazy"),
                                    custom("decoding", "async"),
                                ))
                            })
                        } else {
                            None
                        },
                        icon(path),
                    ),
                )
            };
            el::li(
                (
                    class(entry.map(|_| "asset")),
                    custom("data-id", id.to_string()),
                    custom("aria-current", current.then_some("true")),
                ),
                (
                    control(
                        if current { "Restart" } else { "Play" },
                        if current {
                            "M3 4V10H9M3 10A9 9 0 1 1 5 18"
                        } else {
                            "M6 4L19 12L6 20Z"
                        },
                        "play_entry",
                        false,
                        None,
                    ),
                    el::span(custom("title", title.clone()), title.clone()),
                    el::small(custom("title", hint.clone()), duration),
                    control(
                        "Up",
                        "M6 15L12 9L18 15",
                        "move",
                        i == 0,
                        i.checked_sub(1).map(|j| &ids[j]),
                    ),
                    control(
                        "Down",
                        "M6 9L12 15L18 9",
                        "move",
                        i + 1 == ids.len(),
                        ids.get(i + 2),
                    ),
                    control(
                        "Remove",
                        "M3 6H21M9 6V3H15V6M5 6L6 21H18L19 6M10 10V17M14 10V17",
                        "remove",
                        false,
                        None,
                    ),
                    entry.filter(|a| a.stage() != "Ready").map(|a| {
                        el::div(
                            (),
                            (
                                hint,
                                a.error.is_some().then(|| {
                                    el::button(
                                        (
                                            custom("aria-label", format!("Retry {title}")),
                                            custom("data-action", "retry"),
                                        ),
                                        "Retry",
                                    )
                                }),
                            ),
                        )
                    }),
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
#[el(path)]
struct Glyph {
    #[attr(d)]
    data: &'static str,
}
impl Glyph {
    fn new(data: &'static str) -> Self {
        Self { data }
    }
}

#[derive(Element)]
#[el(svg, viewBox = "0 0 24 24", width = 22, height = 22, fill = "none", stroke = "currentColor", stroke-width = 2, stroke-linecap = "round", stroke-linejoin = "round", bluth::attr::custom("aria-hidden","true"))]
struct Icon {
    #[el]
    resting: Glyph,
    #[el]
    pressed: Option<Glyph>,
}
fn icon(path: &'static str) -> Icon {
    Icon {
        resting: Glyph::new(path),
        pressed: None,
    }
}

#[derive(Element)]
struct KeepInk {
    #[el(input, id = "keep", type = "checkbox", role = "switch")]
    switch: (),
    #[el(span)]
    label: &'static str,
}

#[derive(Element)]
struct Tools {
    #[el(
        button,
        id = "draw",
        title = "Draw",
        bluth::attr::custom("aria-label", "Draw"),
        bluth::attr::custom("aria-pressed", "false")
    )]
    draw: Icon,
    #[el(
        button,
        id = "toggle-queue",
        title = "Playlist",
        bluth::attr::custom("aria-label", "Playlist"),
        bluth::attr::custom("aria-controls", "playlist"),
        bluth::attr::custom("aria-expanded", "false")
    )]
    queue: Icon,
    #[el(
        button,
        id = "fullscreen",
        hidden = true,
        bluth::attr::custom("aria-label", "Fullscreen"),
        bluth::attr::custom("aria-pressed", "false")
    )]
    fullscreen: Icon,
}

#[derive(Element)]
struct Palette {
    #[el(
        button,
        id = "grip",
        title = "Move palette",
        bluth::attr::custom("aria-label", "Move palette with arrow keys")
    )]
    grip: Icon,
    #[el(
        input,
        type = "color",
        id = "ink-color",
        title = "Ink color",
        bluth::attr::custom("aria-label", "Ink color")
    )]
    color: (),
    #[el(label, id = "keep-label")]
    keep: KeepInk,
    #[el(button, id = "clear-mine")]
    mine: &'static str,
    #[el(button, id = "clear")]
    clear: &'static str,
}

#[derive(Element)]
struct Layout {
    #[el(section)]
    player: Player,
    #[el(aside, id = "playlist", hidden = true)]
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
struct ViewerCount {
    #[el]
    eye: Icon,
    #[el(span)]
    count: (),
}

#[derive(Element)]
struct Transport {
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
    #[el(time, id = "time")]
    time: (),
    #[el(
        button,
        id = "viewer-count",
        bluth::attr::custom("popovertarget", "settings"),
        hidden = true
    )]
    viewers: ViewerCount,
    #[el(div, class = "bar")]
    bar: Bar,
    #[el(div, id = "settings", bluth::attr::custom("popover", "auto"))]
    settings: Settings,
    #[el(
        div,
        id = "qualities",
        bluth::attr::custom("popover", "auto"),
        role = "group",
        bluth::attr::custom("aria-label", "Quality and estimated data usage")
    )]
    qualities: Vec<Quality>,
    #[el(
        dialog,
        id = "identity",
        bluth::attr::custom("aria-labelledby", "name-label")
    )]
    identity: Identity,
}

#[derive(Element)]
struct Bar {
    #[el(
        button,
        class = "play",
        title = "Play (Space)",
        bluth::attr::custom("aria-label", "Play"),
        bluth::attr::custom("aria-pressed", "false"),
        disabled = true
    )]
    play: Icon,
    #[el(
        button,
        id = "toggle-controls",
        bluth::attr::custom("aria-label", "Playback controls"),
        bluth::attr::custom("aria-expanded", "false")
    )]
    toggle_controls: Icon,
    #[el(
        button,
        id = "skip",
        title = "Next video",
        bluth::attr::custom("aria-label", "Next video")
    )]
    skip: Icon,
    #[el(
        button,
        id = "mute",
        title = "Sound",
        bluth::attr::custom("aria-label", "Sound"),
        bluth::attr::custom("aria-pressed", "false")
    )]
    sound: Icon,
    #[el(
        input,
        type = "range",
        id = "volume",
        min = "0",
        max = "1",
        step = "0.01",
        value = "1",
        bluth::attr::custom("aria-label", "Volume")
    )]
    volume: (),
    #[el(div, class = "now-playing")]
    now_playing: NowPlaying,
    #[el(p, id = "notice", role = "alert")]
    notice: (),
    #[el(
        button,
        id = "quality",
        disabled = true,
        title = "Video quality",
        bluth::attr::custom("popovertarget", "qualities")
    )]
    quality: &'static str,
    #[el]
    tools: Tools,
}

#[derive(Element)]
struct NowPlaying {
    #[el(strong, id = "status", role = "status")]
    status: &'static str,
    #[el(span, id = "playback-toast", role = "status")]
    playback_toast: (),
}

#[derive(Element)]
struct Loading {
    #[el(strong, role = "status")]
    destination: (),
    #[el(
        progress,
        max = "100",
        bluth::attr::custom("aria-label", "Media preparation")
    )]
    progress: (),
    #[el(span)]
    phase: (),
    #[el(small)]
    elapsed: (),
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
    #[el(div, id = "palette", hidden = true)]
    palette: Palette,
    #[el(span, id = "audio", hidden = true)]
    #[default("Audio only")]
    audio: &'static str,
    #[el(
        button,
        id = "start-playback",
        hidden = true,
        bluth::attr::custom("aria-label", "Start playback")
    )]
    start_playback: Icon,
    #[el(div, id = "loading", hidden = true)]
    loading: Loading,
}

#[derive(Element)]
#[el(button)]
struct Quality {
    #[attr(value)]
    id: &'static str,
    #[el(span)]
    label: &'static str,
    #[el(small)]
    estimate: (),
}

#[derive(Element)]
#[el(tr)]
struct StatHeadings {
    #[el(th, scope = "col")]
    name: &'static str,
    #[el(th, scope = "col", title = "Round trip to the room server")]
    latency: &'static str,
    #[el(th, scope = "col", title = "Playback relative to the room clock")]
    lag: &'static str,
}

#[derive(Element)]
struct ViewerTable {
    #[el(thead)]
    head: StatHeadings,
    #[el(tbody)]
    body: (),
}

#[derive(Element)]
struct Settings {
    #[el(span, id = "presence")]
    presence: &'static str,
    #[el(
        table,
        id = "viewer-stats",
        bluth::attr::custom("aria-label", "Viewer timing")
    )]
    stats: ViewerTable,
    #[el(button, id = "edit-name")]
    edit: &'static str,
}

#[derive(Element)]
struct Identity {
    #[el(form)]
    form: NameForm,
}

#[derive(Element)]
struct NameForm {
    #[el(label, id = "name-label", for = "display-name")]
    label: &'static str,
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
    #[el(button, type = "submit")]
    save: &'static str,
}

#[derive(Element)]
struct Sources {
    #[el(label, for = "url")]
    label: &'static str,
    #[el(
        input,
        id = "url",
        type = "url",
        placeholder = "Paste a video or post link",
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
    #[el(
        button,
        id = "upload",
        title = "Choose files or drop images, audio or video anywhere"
    )]
    upload: &'static str,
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
            message: "Checking invitation…",
            enter: button("enter", "Try again"),
        },
    }
}

pub async fn page() -> impl IntoResponse {
    let player = Player {
        stage: Stage {
            video: (),
            ink: (),
            palette: Palette {
                grip: icon("M9 5v1m6-1v1M9 12v1m6-1v1M9 19v1m6-1v1"),
                color: (),
                keep: KeepInk {
                    switch: (),
                    label: "Keep ink",
                },
                mine: "Clear mine",
                clear: "Clear all",
            },
            audio: "Audio only",
            start_playback: icon("M6 4L20 12 6 20Z"),
            loading: Loading {
                destination: (),
                progress: (),
                phase: (),
                elapsed: (),
            },
        },
        prompt: "Connecting…",
        footer: Transport {
            seek: (),
            preview: (),
            time: (),
            viewers: ViewerCount {
                eye: icon(
                    "M2 12Q6 4 12 4T22 12Q18 20 12 20T2 12Z M15 12A3 3 0 1 1 9 12A3 3 0 1 1 15 12Z",
                ),
                count: (),
            },
            bar: Bar {
                play: Icon {
                    resting: Glyph::new("M6 4L20 12 6 20Z"),
                    pressed: Some(Glyph::new("M6 4H9V20H6ZM15 4H18V20H15Z")),
                },
                toggle_controls: icon("M15 5L8 12L15 19"),
                skip: icon("M5 5L16 12 5 19ZM19 5V19"),
                sound: Icon {
                    resting: Glyph::new("M3 9H7L12 5V19L7 15H3ZM16 10L21 15M16 15L21 10"),
                    pressed: Some(Glyph::new(
                        "M3 9H7L12 5V19L7 15H3ZM16 9Q19 12 16 15M19 6Q25 12 19 18",
                    )),
                },
                volume: (),
                now_playing: NowPlaying {
                    status: "Connecting…",
                    playback_toast: (),
                },
                notice: (),
                quality: "Auto",
                tools: Tools {
                    draw: icon("M4 16L16 4Q18 2 20 4T20 8L8 20L3 21ZM14 6L18 10"),
                    queue: icon("M3 5H21M3 12H11M3 19H11M16 10L22 15L16 20Z"),
                    fullscreen: Icon {
                        resting: Glyph::new("M9 4H4V9M15 4H20V9M4 15V20H9M20 15V20H15"),
                        pressed: Some(Glyph::new("M4 9H9V4M20 9H15V4M9 20V15H4M15 20V15H20")),
                    },
                },
            },
            qualities: [
                ("audio", "Audio"),
                ("144", "144p"),
                ("240", "240p"),
                ("360", "360p"),
                ("480", "480p"),
                ("720", "720p"),
                ("1080", "1080p"),
                ("auto", "Auto"),
            ]
            .into_iter()
            .map(|(id, label)| Quality {
                id,
                label,
                estimate: (),
            })
            .collect(),
            identity: Identity {
                form: NameForm {
                    label: "What’s your name?",
                    name: (),
                    save: "Continue",
                },
            },
            settings: Settings {
                presence: "Connecting…",
                stats: ViewerTable {
                    head: StatHeadings {
                        name: "Viewer",
                        latency: "Latency",
                        lag: "Playback lag",
                    },
                    body: (),
                },
                edit: "Edit name",
            },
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
            upload: "Upload",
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
