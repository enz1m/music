use super::*;

fn playing() -> PlaybackState {
    PlaybackState {
        volume: 1.0,
        muted: false,
        ..PlaybackState::default()
    }
}

fn tagged() -> ReplayGain {
    ReplayGain {
        track_gain_db: Some(-6.0),
        track_peak: Some(0.98),
        album_gain_db: Some(-3.0),
        album_peak: Some(0.99),
    }
}

#[test]
fn the_preamp_clamps_to_its_stated_range_and_refuses_poison() {
    let mut s = ReplayGainState::default();

    s.set_preamp(3.5);
    assert_eq!(s.preamp_db, 3.5);

    s.set_preamp(RG_PREAMP_MIN_DB);
    assert_eq!(s.preamp_db, RG_PREAMP_MIN_DB);
    s.set_preamp(RG_PREAMP_MAX_DB);
    assert_eq!(s.preamp_db, RG_PREAMP_MAX_DB);

    s.set_preamp(40.0);
    assert_eq!(s.preamp_db, RG_PREAMP_MAX_DB, "+40 dB must clamp to +15");
    s.set_preamp(-40.0);
    assert_eq!(s.preamp_db, RG_PREAMP_MIN_DB, "-40 dB must clamp to -15");

    for poison in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let before = s.preamp_db;
        s.set_preamp(poison);
        assert_eq!(
            s.preamp_db, before,
            "{poison} must not reach the gain stage"
        );
    }

    let pb = playing();
    let eq = EqState::default();
    let rg = ReplayGain {
        track_gain_db: Some(-6.0),
        ..ReplayGain::default()
    };
    let lo = ReplayGainState {
        mode: ReplayGainMode::Track,
        prevent_clip: false,
        ..ReplayGainState::default()
    };
    let mut hi = lo;
    hi.set_preamp(6.0);
    assert!(
        effective_sample_scale_with_rg(&pb, &eq, &hi, &rg)
            > effective_sample_scale_with_rg(&pb, &eq, &lo, &rg),
        "a +6 dB preamp must raise the sink's scale"
    );
}

#[test]
fn a_corrupt_tag_cannot_produce_a_destructive_or_infinite_scale() {
    let pb = playing();
    let eq = EqState::default();
    let s = ReplayGainState {
        mode: ReplayGainMode::Track,
        ..ReplayGainState::default()
    };

    let loud = ReplayGain {
        track_gain_db: Some(60.0),
        ..ReplayGain::default()
    };
    let scale = effective_sample_scale_with_rg(&pb, &eq, &s, &loud);
    assert!(scale.is_finite());
    assert!(
        scale <= RG_MAX_SCALAR,
        "a +60 dB tag must be capped at {RG_MAX_SCALAR}, got {scale}"
    );

    for peak in [0.0_f32, -0.5, f32::NAN, f32::INFINITY] {
        let odd = ReplayGain {
            track_gain_db: Some(6.0),
            track_peak: Some(peak),
            ..ReplayGain::default()
        };
        let sc = effective_sample_scale_with_rg(&pb, &eq, &s, &odd);
        assert!(
            sc.is_finite(),
            "peak {peak} produced a non-finite scale {sc}"
        );
        assert!(sc <= RG_MAX_SCALAR);
    }
}
