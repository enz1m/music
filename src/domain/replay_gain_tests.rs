use super::*;

fn playing() -> PlaybackState {
    PlaybackState {
        volume: 1.0,
        muted: false,
        ..PlaybackState::default()
    }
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
