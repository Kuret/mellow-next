use super::*;

#[derive(Clone, Copy)]
pub(super) struct Theme {
    pub dark: bool,
    pub top: Rgba,
    pub bottom: Rgba,
    pub ink: Rgba,
    pub sub: Rgba,
    pub quiet: Rgba,
    pub accent: Rgba,
    pub panel: Rgba,
    pub active: Rgba,
    pub field: Rgba,
    pub hover: Rgba,
    pub line: Rgba,
    pub border: Rgba,
    pub danger: Rgba,
    pub canvas: Rgba,
}
impl Theme {
    pub fn from(name: &str, system: WindowAppearance) -> Self {
        let dark = matches!(
            system,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        match name {
            "Dusk" => Self::night(0x282e40, 0x353247, 0xb7c5ff),
            "Graphite" => Self::night(0x252629, 0x202124, 0xb1caff),
            "Rose" => Self::day(0xf2e5e3, 0xe8e1eb, 0x8c4973),
            "Mist" => Self::day(0xe4eaf3, 0xdedff0, 0x455b9a),
            _ if dark => Self::night(0x242832, 0x272732, 0xaabffc),
            _ => Self::day(0xe9ecf3, 0xe2e4ef, 0x495995),
        }
    }
    fn day(top: u32, bottom: u32, accent: u32) -> Self {
        Self {
            dark: false,
            top: rgb(top),
            bottom: rgb(bottom),
            accent: rgb(accent),
            ink: rgb(0x252737),
            sub: rgb(0x505568),
            quiet: rgb(0x676d80),
            hover: rgba(0x202a430e),
            field: rgba(0xffffff67),
            panel: rgb(0xf9fafd),
            active: rgba(0xffffffdf),
            line: rgba(0x22284919),
            border: rgba(0xffffffa2),
            danger: rgb(0xb22e40),
            canvas: rgb(0xf8f9fc),
        }
    }
    fn night(top: u32, bottom: u32, accent: u32) -> Self {
        Self {
            dark: true,
            top: rgb(top),
            bottom: rgb(bottom),
            accent: rgb(accent),
            ink: rgb(0xf1f2f7),
            sub: rgb(0xc9ccd9),
            quiet: rgb(0xa6aabc),
            hover: rgba(0xffffff10),
            field: rgba(0xffffff13),
            panel: rgb(0x30333e),
            active: rgba(0xffffff21),
            line: rgba(0xffffff18),
            border: rgba(0xffffff15),
            danger: rgb(0xff9ca6),
            canvas: rgb(0x1e2029),
        }
    }
    pub fn bg(self) -> Background {
        linear_gradient(
            155.,
            linear_color_stop(self.top, 0.),
            linear_color_stop(self.bottom, 1.),
        )
    }
    pub fn shadow(self) -> BoxShadow {
        BoxShadow {
            inset: false,
            color: if self.dark {
                rgba(0x080a1456)
            } else {
                rgba(0x18214124)
            }
            .into(),
            offset: point(px(0.), px(10.)),
            blur_radius: px(36.),
            spread_radius: px(-5.),
        }
    }
    pub fn subtle(self) -> BoxShadow {
        BoxShadow {
            inset: false,
            color: if self.dark {
                rgba(0x0b102427)
            } else {
                rgba(0x18214113)
            }
            .into(),
            offset: point(px(0.), px(1.)),
            blur_radius: px(3.),
            spread_radius: px(0.),
        }
    }
}

pub(super) fn icon(name: &'static str, side: f32) -> Svg {
    svg().path(name).size(px(side)).flex_none()
}
pub(super) fn hbox() -> Div {
    div().flex().flex_row().items_center()
}
pub(super) fn vbox() -> Div {
    div().flex().flex_col()
}
pub(super) fn center() -> Div {
    hbox().justify_center()
}
pub(super) fn place(rect: Rect) -> Div {
    div()
        .absolute()
        .left(rect.left())
        .top(rect.top())
        .w(rect.size.width)
        .h(rect.size.height)
}
pub(super) fn ellipsis(label: impl Into<SharedString>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(label.into())
}
pub(super) fn caption(label: impl Into<SharedString>, color: Rgba) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(label.into())
}
pub(super) fn keycap(label: impl Into<SharedString>, color: Rgba) -> Div {
    center()
        .h(px(19.))
        .min_w(px(18.))
        .px(px(4.))
        .rounded(px(4.))
        .text_size(px(10.5))
        .border_1()
        .border_color(Rgba { a: 0.19, ..color })
        .text_color(color)
        .child(label.into())
}
pub(super) fn popup_card(p: Theme) -> Div {
    vbox()
        .bg(p.panel)
        .text_color(p.ink)
        .border_1()
        .border_color(p.border)
        .rounded(px(14.))
        .shadow(vec![p.shadow(), p.subtle()])
}
pub(super) struct Hint(pub SharedString);
impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .rounded(px(6.))
            .text_size(px(12.))
            .text_color(rgb(0xf6f7fb))
            .bg(rgb(0x252932))
            .px(px(9.))
            .py(px(5.))
            .max_w(px(356.))
            .shadow_md()
            .child(self.0.clone())
    }
}
pub(super) fn hint(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let label = label.into();
    move |_, cx| cx.new(|_| Hint(label.clone())).into()
}

pub(super) fn space_icon(label: &str, index: usize) -> &'static str {
    if index == 0 {
        return "house";
    }
    let label = label.to_lowercase();
    if label.contains("work") || label.contains("werk") {
        return "briefcase-business";
    }
    if label.contains("dev") || label.contains("code") {
        return "code-xml";
    }
    if label.contains("read") || label.contains("book") {
        return "book-open";
    }
    if label.contains("travel") {
        return "mountain";
    }
    ["layers", "compass", "coffee", "folder", "star", "globe"][index % 6]
}
pub(super) fn tint(index: usize, dark: bool) -> Rgba {
    let colors = if dark {
        [0xacc4ff, 0xd9b7ff, 0x95d3cc, 0xffbb95, 0xffadc8, 0xe6cf85]
    } else {
        [0x5767a2, 0x8e5bb6, 0x387e79, 0xa85a3b, 0xb44a72, 0x906511]
    };
    rgb(colors[index % colors.len()])
}

// Explicit line boundaries protect a long ASCII host from ellipsis
// and clipping. The last label and port must always be visible.
pub(super) fn origin_height(origin: &str) -> f32 {
    origin.len().div_ceil(28) as f32 * 18. + 26.
}
pub(super) fn origin_row(origin: &str, p: Theme) -> Div {
    let origin = origin
        .as_bytes()
        .chunks(28)
        .map(|part| String::from_utf8_lossy(part))
        .collect::<Vec<_>>()
        .join("\n");
    div()
        .flex_none()
        .mx(px(6.))
        .mb(px(8.))
        .p(px(9.))
        .rounded(px(9.))
        .bg(p.field)
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .line_height(px(18.))
        .child(origin)
}
