use super::*;

const FIXTURE_RSS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
  <channel>
    <title>Test Show</title>
    <description>A test podcast.</description>
    <item>
      <title>Episode 1</title>
      <guid>ep-1</guid>
      <enclosure url="https://example.com/ep1.mp3" length="12345" type="audio/mpeg"/>
    </item>
    <item>
      <title>Episode 2 (no audio)</title>
      <guid>ep-2</guid>
    </item>
    <item>
      <title>Episode 3</title>
      <guid>ep-3</guid>
      <enclosure url="https://example.com/ep3.mp3" type="audio/mpeg"/>
    </item>
  </channel>
</rss>"#;

#[test]
fn opml_round_trip_preserves_url_and_carries_absolute_anchor() {
    let feeds = vec![
        PodcastFeed {
            feed_url: "https://example.com/reply-all".to_string(),
            title: "Reply All".to_string(),
            description: String::new(),
            episodes: Vec::new(),
            status: FeedStatus::Loaded,
            ..Default::default()
        },
        PodcastFeed {
            feed_url: "https://bbc.co.uk/iot.rss".to_string(),
            title: "In Our Time".to_string(),
            description: String::new(),
            episodes: Vec::new(),
            status: FeedStatus::Loaded,
            ..Default::default()
        },
    ];
    let opml = export_opml(&feeds);

    assert_eq!(
        opml.matches(r#"xmlUrl="https://example.com/reply-all""#)
            .count(),
        1,
        "exported OPML must carry xmlUrl= as a literal attribute"
    );
    assert_eq!(
        opml.matches(r#"xmlUrl="https://bbc.co.uk/iot.rss""#)
            .count(),
        1
    );
    assert!(opml.contains(r#"text="Reply All""#));
    assert!(opml.contains(r#"text="In Our Time""#));

    let parsed = import_opml(&opml);
    assert_eq!(parsed.len(), 2);
    assert_eq!(
        parsed[0],
        (
            "Reply All".to_string(),
            "https://example.com/reply-all".to_string()
        )
    );
    assert_eq!(
        parsed[1],
        (
            "In Our Time".to_string(),
            "https://bbc.co.uk/iot.rss".to_string()
        )
    );
}

#[derive(Clone)]
struct FixtureTransport {
    calls: Arc<std::sync::atomic::AtomicUsize>,
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

impl Transport for FixtureTransport {
    fn fetch(
        &self,
        request: &RemoteRequest,
        _policy: &UrlPolicy,
        limits: &TransportLimits,
        cancel: &CancelSignal,
        _progress: &mut dyn FnMut(enzui_resources::TransferProgress),
    ) -> Result<TransportResponse, TransportError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(limits, &FEED_LIMITS);
        if cancel.is_cancelled() {
            return Err(TransportError::Cancelled(CancelCause::Cancelled));
        }
        Ok(TransportResponse {
            status: self.status,
            body: self.body.clone(),
            final_url: request.safe_url().clone(),
            peer_class: enzui_core::url_policy::AddressClass::Public,
            headers: vec![("content-type".into(), self.content_type.into())],
        })
    }
}

fn request(url: &str) -> FetchRequest {
    FetchRequest {
        url: url.to_string(),
        generation: 1,
        cancel: CancelSignal::new(),
    }
}

#[test]
fn unsafe_urls_are_refused_before_the_injected_transport_moves_bytes() {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let transport = FixtureTransport {
        calls: calls.clone(),
        status: 200,
        content_type: "application/rss+xml",
        body: FIXTURE_RSS.as_bytes().to_vec(),
    };
    for url in [
        "http://example.com/feed",
        "https://user:secret@example.com/feed",
        "filex://example.com/feed",
    ] {
        let result = fetch_with_transport(request(url), &transport, REMOTE_POLICY);
        assert!(result.result.is_err(), "{url} must be refused");
    }
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[test]
fn response_status_type_size_and_error_text_are_bounded() {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let base = |status, content_type, body: Vec<u8>| FixtureTransport {
        calls: calls.clone(),
        status,
        content_type,
        body,
    };
    let bad_status = fetch_with_transport(
        request("https://example.com/status"),
        &base(503, "application/rss+xml", FIXTURE_RSS.as_bytes().to_vec()),
        REMOTE_POLICY,
    );
    assert!(bad_status.result.unwrap_err().contains("HTTP 503"));

    let binary = fetch_with_transport(
        request("https://example.com/binary"),
        &base(
            200,
            "application/octet-stream",
            FIXTURE_RSS.as_bytes().to_vec(),
        ),
        REMOTE_POLICY,
    );
    assert!(
        binary
            .result
            .unwrap_err()
            .contains("no podcast at this address")
    );

    let huge = fetch_with_transport(
        request("https://example.com/huge"),
        &base(
            200,
            "application/rss+xml",
            vec![b'x'; MAX_FEED_BYTES as usize + 1],
        ),
        REMOTE_POLICY,
    );
    assert!(huge.result.unwrap_err().contains("larger than"));
    assert!(actionable_error("x".repeat(1000)).chars().count() <= MAX_ERROR_CHARS);
}

#[test]
fn a_local_feed_must_be_a_regular_file_and_opml_cannot_name_one() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("feed.xml");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    assert!(feed_ops::read_local_feed(fifo.to_str().unwrap()).is_err());

    let real = dir.path().join("real.xml");
    std::fs::write(&real, FIXTURE_RSS).unwrap();
    let link = dir.path().join("link.xml");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(feed_ops::read_local_feed(link.to_str().unwrap()).is_err());
    assert!(feed_ops::read_local_feed(real.to_str().unwrap()).is_ok());

    let opml = r#"<opml><body>
        <outline type="rss" text="Local" xmlUrl="FILE:///etc/passwd"/>
        <outline type="rss" text="Remote" xmlUrl="https://example.com/feed.rss"/>
    </body></opml>"#;
    assert_eq!(
        import_opml(opml),
        [(
            "Remote".to_string(),
            "https://example.com/feed.rss".to_string()
        )]
    );
}

#[test]
fn an_address_that_cannot_be_fetched_is_refused_with_the_reason() {
    assert!(check_feed_url("https://example.com/feed.rss").is_ok());
    for refused in [
        "http://example.com/feed.rss",
        "example.com/feed.rss",
        "hello",
    ] {
        let reason = check_feed_url(refused).expect_err(refused);
        assert!(reason.contains("https://"), "{refused}: {reason}");
    }
}
