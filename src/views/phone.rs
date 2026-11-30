//! Phone-only view code: the bottom navigation bar, the solid player / title bars and the
//! country chips.

use iced::Element;
use iced::Length;
use iced::widget::column;

use super::BarEdge;
use crate::domain::View;
use crate::{Message, MusicApp};

/// The app wrapped in the phone's bottom navigation bar.
pub(crate) fn nav_frame<'a>(music: &'a MusicApp, app: Element<'a, Message>) -> Element<'a, Message> {
    // Phone: the sections in a bottom bar (the mini player sits above it)
    use enzui_widgets::phone::{NavItem, enz_nav_frame_above_bar};
    let cur = music.current_view;
    let item = |icon: &'static str, view: View| NavItem::new(icon, view.label(), cur == view, Message::SelectView(view));
    let items = vec![
        item("music", View::Home),
        item("disc-3", View::Albums),
        item("mic-vocal", View::Artists),
        item("list-music", View::Playlist),
        item("radio", View::Radio),
    ];
    let mut page = iced::widget::column![iced::widget::container(app).height(Length::Fill)];
    // say so before a tap fails: GStreamer without MP3 / FLAC decoders plays nothing here
    if !common_formats_playable() {
        page = page.push(
            iced::widget::container(
                iced::widget::text(
                    "Music can't play MP3 or FLAC yet: install gst-plugins-good and gst-libav.",
                )
                .size(12.5),
            )
            .padding([8, 16])
            .width(Length::Fill)
            .style(|theme: &iced::Theme| {
                let p = enzui_widgets::theme_lookup::palette(theme);
                iced::widget::container::Style {
                    background: Some(iced::Background::Color(iced::Color { a: 0.18, ..p.danger })),
                    text_color: Some(p.text),
                    ..Default::default()
                }
            }),
        );
    }
    // the sections swipe sideways too; with a floating bar, the page (and its player bar) ends
    // above the pill
    enz_nav_frame_above_bar(page, items)
}

/// GStreamer has an MP3 and a FLAC decoder (gst-plugins-good / gst-libav), checked once
fn common_formats_playable() -> bool {
    static OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OK.get_or_init(|| {
        if gstreamer::init().is_err() {
            return false;
        }
        let any = |names: &[&str]| names.iter().any(|n| gstreamer::ElementFactory::find(n).is_some());
        any(&["mpg123audiodec", "avdec_mp3", "mpg123"]) && any(&["flacdec", "avdec_flac"])
    })
}

/// A phone's floating bar: solid, as a phone has no compositor blur.
pub(super) fn frosted_bar<'a>(content: Element<'a, Message>, edge: BarEdge) -> Element<'a, Message> {
    // a phone has no compositor blur behind app surfaces, so a frosted bar would be clear with
    // the list showing through it; a solid bar in the page's raised surface colour instead
    // BarEdge::Top: the page fades into the bar from above (the player bar at the bottom);
    // BarEdge::Bottom: the title band
    let player = matches!(edge, BarEdge::Top);
    let bar = iced::widget::container(content)
        .width(Length::Fill)
        .style(move |theme: &iced::Theme| {
            let p = enzui_widgets::theme_lookup::palette(theme);
            iced::widget::container::Style {
                // the title band is the page's own colour (no band); the player bar is raised
                background: Some(iced::Background::Color(if player { p.surface_alt } else { p.background })),
                ..Default::default()
            }
        });
    match edge {
        BarEdge::Top => column![super::player::bar_fade(), bar].into(),
        BarEdge::Bottom => bar.into(),
    }
}

/// The country list as one sideways-scrolling line of chips.
pub(crate) fn country_chips<'a>(selected: &str) -> Element<'a, Message> {
    use crate::podcasts::charts::COUNTRIES;
    enzui_widgets::phone::enz_chip_row(
        COUNTRIES
            .iter()
            .map(|(code, name)| {
                (
                    name.trim_start_matches("the ").to_owned(),
                    selected == *code,
                    Message::PodcastChartsCountry((*code).to_owned()),
                )
            })
            .collect(),
    )
}
