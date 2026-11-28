use super::*;

#[test]
fn an_image_the_person_left_alone_follows_the_display_setting() {
    let collapsed = ImageState::new(ImageDisplay::Collapsed);
    assert!(collapsed.folded("asset:a.png", 0));
    let expanded = ImageState::new(ImageDisplay::FullWidth);
    assert!(!expanded.folded("asset:a.png", 0));
    assert!(!ImageState::new(ImageDisplay::Thumbnail).folded("asset:a.png", 0));
    assert!(ImageState::new(ImageDisplay::Thumbnail).thumbnails());
    assert!(!expanded.thumbnails());
}

#[test]
fn toggling_an_occurrence_leaves_the_other_occurrences_to_the_setting() {
    let mut images = ImageState::new(ImageDisplay::FullWidth);
    images.toggle("asset:a.png", 1);
    assert!(images.folded("asset:a.png", 1));
    assert!(!images.folded("asset:a.png", 0));
    assert!(!images.folded("asset:b.png", 1));
    images.toggle("asset:a.png", 1);
    assert!(!images.folded("asset:a.png", 1));
}

#[test]
fn an_image_is_read_once_and_not_when_the_view_has_it() {
    let mut images = ImageState::new(ImageDisplay::FullWidth);
    assert!(images.start_loading("asset:a.png"));
    assert!(!images.start_loading("asset:a.png"));
    images.insert(
        "asset:b.png".to_owned(),
        Arc::new(Image::from_bytes(ImageFormat::Png, Vec::new())),
    );
    assert!(images.contains("asset:b.png"));
    assert!(images.get("asset:b.png").is_some());
    assert!(!images.start_loading("asset:b.png"));
}

#[test]
fn the_waiting_send_comes_back_only_after_the_last_save() {
    let mut images = ImageState::new(ImageDisplay::FullWidth);
    images.start_save();
    images.start_save();
    assert!(images.saving());
    images.send_after_saves(DraftSend::Now);
    images.finish_save();
    assert!(images.take_waiting_send().is_none());
    images.finish_save();
    assert!(!images.saving());
    assert!(matches!(images.take_waiting_send(), Some(DraftSend::Now)));
    assert!(images.take_waiting_send().is_none());
}

#[test]
fn a_failed_save_drops_the_waiting_send() {
    let mut images = ImageState::new(ImageDisplay::FullWidth);
    images.start_save();
    images.send_after_saves(DraftSend::Normal);
    images.finish_save();
    images.drop_waiting_send();
    assert!(images.take_waiting_send().is_none());
}

#[test]
fn the_source_of_an_image_line_is_inside_its_parentheses() {
    assert_eq!(image_source("![image](asset:a.png)"), "asset:a.png");
    assert_eq!(image_source("no image"), "");
}
