use super::*;

#[test]
fn delivered_comments_change_only_when_the_store_delivers_other_threads() {
    let mut delivered = DeliveredComments::default();
    let threads: Arc<[CommentThread]> = Arc::from(Vec::new());
    assert!(delivered.deliver(&threads));
    assert!(!delivered.deliver(&threads));
    assert!(delivered.deliver(&Arc::from(Vec::new())));
}
