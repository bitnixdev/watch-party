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
    #[el(button, id = "logout", hidden = true)]
    #[default("Sign out")]
    logout: &'static str,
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
    quality: (),
    #[el(p, id = "estimate")]
    cost: (),
    #[el(p, id = "usage")]
    usage: (),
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
        placeholder = "YouTube video URL",
        hidden = true,
        bluth::attr::custom("aria-label", "YouTube video URL")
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
        limit: Limit::new("Data limit"),
        join: button("join", "Join playback"),
    };
    let controls = Controls::new(button("play", "Play"), "Skip");
    let player = Player {
        stage: Stage::new(gate),
        status: Status::new("Connecting…"),
        controls,
        seek: (),
        preview: (),
        preview_option: PreviewOption::new("Show previews while scrubbing"),
        pending: (),
        settings: (),
        notice: (),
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
                logout: "Sign out",
            },
            main: Layout { player, queue },
        },
    }
}
