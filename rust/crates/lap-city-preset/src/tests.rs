use super::*;

const NOW: u64 = 1_000;

fn ready() -> Frame {
    fixture(Scene::CityReady, NOW, 40)
}
fn rejected(mut edit: impl FnMut(&mut Frame), expected: Denial) {
    let mut frame = ready();
    edit(&mut frame);
    let mut panel = SyntheticPanel::new(frame);
    let evidence = Recognizer.inspect(&panel.current);
    let result = authorize(&panel.current, &evidence, NOW, Approval::OneTap)
        .and_then(|permit| panel.consume(permit, NOW));
    assert_eq!(result, Err(expected));
    assert_eq!(panel.taps, 0);
    assert_eq!(panel.last_point, None);
}

#[test]
fn public_release_gate_and_offline_checks_are_explicit() {
    assert_eq!(
        release_support(),
        ReleaseSupport::Unavailable { reasons: BLOCKERS }
    );
    assert_eq!(
        offline_self_check(),
        OfflineCheck {
            passed: 15,
            total: 15
        }
    );
}

#[test]
fn semantic_selection_uses_observed_bounds_not_a_recipe() {
    let mut panel = SyntheticPanel::new(fixture(Scene::CityReady, NOW, 12));
    let evidence = Recognizer.inspect(&panel.current);
    let permit = authorize(&panel.current, &evidence, NOW, Approval::OneTap).unwrap();
    // Two separately prepared authorizations on the same initial panel do not
    // cause a second tap when the first consumes and invalidates the frame.
    let duplicate = authorize(&panel.current, &evidence, NOW, Approval::OneTap).unwrap();
    panel.consume(permit, NOW).unwrap();
    assert_eq!(panel.last_point, Some((57, 70)));
    assert_eq!(panel.consume(duplicate, NOW), Err(Denial::Changed));
    assert_eq!(panel.taps, 1);
}

#[test]
fn fails_closed_on_wrong_release_or_unknown_context() {
    rejected(
        |f| f.release.application = "not-fixture",
        Denial::Unsupported,
    );
    rejected(|f| f.release.locale = "ru-RU", Denial::Unsupported);
    rejected(|f| f.release.build = "future", Denial::Unsupported);
    rejected(|f| f.overlay = true, Denial::Blocked);
    rejected(|f| f.complete = false, Denial::Incomplete);
    rejected(
        |f| f.spans.resize(MAX_SPANS + 1, f.spans[0].clone()),
        Denial::Incomplete,
    );
}

#[test]
fn lexicon_checks_exact_unique_heading_and_button() {
    rejected(
        |f| f.spans[0].text = "OTHER LOCATION",
        Denial::MissingOrAmbiguous,
    );
    rejected(|f| f.spans[0].visible = false, Denial::MissingOrAmbiguous);
    rejected(
        |f| f.spans.push(f.spans[0].clone()),
        Denial::MissingOrAmbiguous,
    );
    rejected(
        |f| f.spans[1].text = "TRAINING COLLECT READY VIP",
        Denial::MissingOrAmbiguous,
    );
    rejected(
        |f| f.spans[1].text = "training collect ready",
        Denial::MissingOrAmbiguous,
    );
    rejected(|f| f.spans[1].text = "COLLECT", Denial::MissingOrAmbiguous);
    rejected(
        |f| {
            let mut b = f.spans[1].clone();
            b.visible = false;
            f.spans.push(b)
        },
        Denial::MissingOrAmbiguous,
    );
    rejected(
        |f| f.spans[1].role = Role::Text,
        Denial::NotAnEligibleControl,
    );
    rejected(|f| f.spans[1].enabled = false, Denial::NotAnEligibleControl);
    rejected(|f| f.spans[1].visible = false, Denial::NotAnEligibleControl);
    rejected(
        |f| f.spans[1].exclusive_hit_target = false,
        Denial::NotAnEligibleControl,
    );
}

#[test]
fn refuses_invalid_bounds_clipping_and_overlap() {
    rejected(|f| f.width = 0, Denial::InvalidGeometry);
    rejected(|f| f.height = MAX_DIMENSION + 1, Denial::InvalidGeometry);
    rejected(
        |f| f.spans[1].bounds.right = u32::MAX,
        Denial::InvalidGeometry,
    );
    rejected(
        |f| f.spans[1].bounds.left = f.spans[1].bounds.right,
        Denial::InvalidGeometry,
    );
    rejected(
        |f| f.spans[1].bounds.bottom = f.spans[1].bounds.top + 1,
        Denial::InvalidGeometry,
    );
    rejected(
        |f| f.spans[0].bounds = f.spans[1].bounds,
        Denial::InvalidGeometry,
    );
}

#[test]
fn exact_capture_identity_revalidation_and_freshness() {
    let mut a = SyntheticPanel::new(ready());
    let mut b = SyntheticPanel::new(ready()); // identical content, different capture
    let evidence = Recognizer.inspect(&a.current);
    assert!(matches!(
        authorize(&b.current, &evidence, NOW, Approval::OneTap),
        Err(Denial::Changed)
    ));
    let permit = authorize(&a.current, &evidence, NOW, Approval::OneTap).unwrap();
    assert_eq!(b.consume(permit, NOW), Err(Denial::Changed));
    let permit = authorize(&a.current, &evidence, NOW, Approval::OneTap).unwrap();
    assert_eq!(
        a.consume(permit, NOW + MAX_FRAME_AGE_MS + 1),
        Err(Denial::Stale)
    );
    let permit = authorize(&a.current, &evidence, NOW, Approval::OneTap).unwrap();
    a.current = Arc::new(ready()); // same layout cannot revive stale permit
    assert_eq!(a.consume(permit, NOW), Err(Denial::Changed));
    assert_eq!((a.taps, b.taps), (0, 0));
}
