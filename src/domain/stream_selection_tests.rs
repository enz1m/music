use super::*;
use crate::podcasts::{FeedStatus, PodcastEpisode, PodcastFeed};
use crate::radio::RadioState;

fn one_track_library() -> Library {
    let mut lib = Library::new();
    lib.add_track(super::load_current_track_tests::track_with_duration(123.0));
    lib.reindex();
    lib
}

fn feed() -> PodcastFeed {
    PodcastFeed {
        feed_url: "https://example.com/show.rss".into(),
        title: "Example Show".into(),
        description: String::new(),
        episodes: vec![PodcastEpisode {
            guid: "ep-1".into(),
            title: "The First Episode".into(),
            audio_url: Some("https://x/1.mp3".into()),
            ..Default::default()
        }],
        status: FeedStatus::Loaded,
        ..Default::default()
    }
}
