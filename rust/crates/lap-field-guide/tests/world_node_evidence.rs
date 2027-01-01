//! Offline replay of the externally supplied field-lumber.png from Kochalog.
//! The picture is not bundled or downloaded by tests. See docs/gameplay/auto-gather.md.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires LAP_TEST_WORLD_NODE_PNG and trusted local Tesseract English"]
fn real_node_card_is_not_a_completed_march() {
    use lap_field_guide::{reader, Focus};
    let path=std::env::var_os("LAP_TEST_WORLD_NODE_PNG").expect("public node-card fixture path");
    let provider=reader::default_provider(reader::Language::English).unwrap();
    let node=reader::read_png_focused(std::path::Path::new(&path), &provider, Focus::Expedition)
        .unwrap().expect("public resource node card");
    assert_eq!(node.scene,"Мировой сбор · карточка точки");
    assert_eq!((node.target, node.measurement),(None,None));
}
