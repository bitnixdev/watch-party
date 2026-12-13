use axum::response::IntoResponse;
use bluth::Element;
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
    #[el(script, type = "module", src = "/client.js")]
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
}

#[derive(Element)]
struct Layout {
    #[el(section)]
    player: Player,
    #[el(aside)]
    queue: Queue,
}

#[derive(Element)]
struct Player {
    #[el(div, class = "stage")]
    stage: Stage,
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
    #[el(div, class = "row controls")]
    controls: Controls,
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
    #[el(div, id = "gate")]
    gate: Gate,
}

#[derive(Element)]
struct Gate {
    #[el(h2, id = "prompt")]
    prompt: &'static str,
    #[el(label, for = "quality")]
    label: &'static str,
    #[el(select, id = "quality")]
    #[el(option, value = "240")]
    quality: &'static str,
    #[el(p, id = "estimate")]
    cost: (),
    #[el]
    join: Button,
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
struct Queue {
    #[el(h2, id = "heading")]
    title: &'static str,
    #[el(ol, id = "queue")]
    list: (),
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

pub async fn page() -> impl IntoResponse {
    let gate = Gate::new(
        "Join playback",
        "Data limit",
        "Data saver · 240p",
        button("join", "Join playback"),
    );
    let controls = Controls::new(button("play", "Play"), "Skip");
    let player = Player {
        stage: Stage::new(gate),
        status: Status::new("Connecting…"),
        controls,
        seek: (),
        notice: (),
    };
    let queue = Queue::new("Queue", button("add", "Add test clip"));
    Page {
        head: Head::new("Watch Party"),
        body: Body {
            header: Header {
                title: "Watch Party",
                presence: "Connecting…",
            },
            main: Layout { player, queue },
        },
    }
}
