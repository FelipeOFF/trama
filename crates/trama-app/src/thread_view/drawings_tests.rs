use super::*;

fn key(kind: DrawingKind, source: &str) -> DrawingKey {
    DrawingKey {
        kind,
        source: source.to_owned(),
    }
}

#[test]
fn a_drawing_is_started_once_and_counts_as_pending_until_it_finishes() {
    let mut drawings = Drawings::default();
    let diagram = key(DrawingKind::Mermaid, "graph TD; A-->B");
    let formula = key(DrawingKind::Math, "x^2");
    let keys = HashSet::from([diagram.clone(), formula.clone()]);
    let mut missing = drawings.missing(keys.clone());
    missing.sort_by(|a, b| a.source.cmp(&b.source));
    assert_eq!(missing, vec![diagram.clone(), formula.clone()]);
    drawings.start(diagram.clone(), Task::ready(()));
    drawings.start(formula, Task::ready(()));
    assert!(drawings.missing(keys).is_empty());
    assert_eq!(drawings.pending(), 2);
    assert!(drawings.finish(&diagram, Drawn::Failed));
    assert_eq!(drawings.pending(), 1);
    assert!(drawings.ready(&diagram).is_none());
}

#[test]
fn a_drawing_the_document_let_go_of_is_not_finished() {
    let mut drawings = Drawings::default();
    let diagram = key(DrawingKind::Mermaid, "graph TD; A-->B");
    drawings.start(diagram.clone(), Task::ready(()));
    assert!(drawings.release_unshown(&HashSet::new()).is_empty());
    assert_eq!(drawings.pending(), 0);
    assert!(!drawings.finish(&diagram, Drawn::Failed));
    assert_eq!(
        drawings.missing(HashSet::from([diagram.clone()])),
        vec![diagram]
    );
}

#[test]
fn releasing_keeps_the_drawings_the_document_still_shows() {
    let mut drawings = Drawings::default();
    let kept = key(DrawingKind::Math, "x");
    let dropped = key(DrawingKind::Math, "y");
    drawings.start(kept.clone(), Task::ready(()));
    drawings.start(dropped, Task::ready(()));
    drawings.release_unshown(&HashSet::from([kept.clone()]));
    assert_eq!(drawings.pending(), 1);
    assert!(drawings.missing(HashSet::from([kept])).is_empty());
    assert!(drawings.release_all().is_empty());
    assert_eq!(drawings.pending(), 0);
}

#[test]
fn each_occurrence_of_a_diagram_shows_its_source_on_its_own() {
    let mut drawings = Drawings::default();
    assert!(!drawings.shows_source("graph", 0));
    assert!(drawings.show_source("graph", 1, true));
    assert!(!drawings.show_source("graph", 1, true));
    assert!(drawings.shows_source("graph", 1));
    assert!(!drawings.shows_source("graph", 0));
    assert!(drawings.show_source("graph", 1, false));
    assert!(!drawings.show_source("graph", 1, false));
    assert!(!drawings.show_source("other", 0, false));
}
