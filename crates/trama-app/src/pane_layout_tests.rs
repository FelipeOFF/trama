use super::{Axis, Direction, Node};

fn shares(node: &Node<u32>) -> Vec<f32> {
    match node {
        Node::Split { children, .. } => children.iter().map(|(_, share)| *share).collect(),
        Node::Leaf(_) => vec![],
    }
}

#[test]
fn splitting_a_leaf_puts_the_new_one_on_the_side() {
    let mut right = Node::Leaf(1);
    assert!(right.split(1, 2, Direction::Right));
    assert_eq!(right.leaves(), vec![1, 2]);
    assert!(matches!(
        right,
        Node::Split {
            axis: Axis::Horizontal,
            ..
        }
    ));

    let mut up = Node::Leaf(1);
    assert!(up.split(1, 2, Direction::Up));
    assert_eq!(up.leaves(), vec![2, 1]);
    assert!(matches!(
        up,
        Node::Split {
            axis: Axis::Vertical,
            ..
        }
    ));
    assert!(!up.split(9, 3, Direction::Left), "no such leaf");
}

#[test]
fn a_split_along_the_same_axis_takes_a_sibling_with_half_the_room() {
    let mut tree = Node::Leaf(1);
    tree.split(1, 2, Direction::Right);
    tree.split(1, 3, Direction::Right);
    assert_eq!(tree.leaves(), vec![1, 3, 2]);
    assert_eq!(shares(&tree), vec![0.5, 0.5, 1.]);

    tree.split(2, 4, Direction::Down);
    assert_eq!(tree.leaves(), vec![1, 3, 2, 4]);
    assert_eq!(shares(&tree).len(), 3, "the column of 2 and 4 nests");
}

#[test]
fn removing_a_leaf_gives_way_to_the_sibling() {
    let mut tree = Node::Leaf(1);
    tree.split(1, 2, Direction::Right);
    tree.split(2, 3, Direction::Down);
    assert_eq!(tree.remove(3), Some(2), "2 was above 3");
    assert_eq!(tree.leaves(), vec![1, 2]);
    assert_eq!(
        shares(&tree),
        vec![1., 1.],
        "the column of one gave way to 2"
    );

    assert_eq!(tree.remove(1), Some(2));
    assert_eq!(tree, Node::Leaf(2));
    assert_eq!(tree.remove(2), None, "the root stays");
    assert_eq!(tree.remove(9), None);
}

#[test]
fn a_split_left_with_a_split_of_its_axis_takes_its_children() {
    let mut tree = Node::Leaf(1);
    tree.split(1, 2, Direction::Down);
    tree.split(2, 3, Direction::Right);
    tree.split(3, 4, Direction::Down);
    // 1 above; below, 2 beside the column of 3 and 4.
    assert_eq!(
        tree.remove(2),
        Some(3),
        "the column of 3 and 4 was next to it"
    );
    assert_eq!(tree.leaves(), vec![1, 3, 4]);
    assert_eq!(shares(&tree), vec![1., 0.5, 0.5]);
}

#[test]
fn the_neighbor_is_the_leaf_past_the_edge_level_with_the_center() {
    let mut tree = Node::Leaf(1);
    tree.split(1, 2, Direction::Right);
    tree.split(2, 3, Direction::Down);
    // 1 on the left; 2 above 3 on the right.
    assert_eq!(tree.neighbor(1, Direction::Right), Some(2));
    assert_eq!(tree.neighbor(3, Direction::Left), Some(1));
    assert_eq!(tree.neighbor(2, Direction::Down), Some(3));
    assert_eq!(tree.neighbor(3, Direction::Up), Some(2));
    assert_eq!(tree.neighbor(1, Direction::Left), None);
    assert_eq!(tree.neighbor(2, Direction::Up), None);
    assert_eq!(tree.neighbor(9, Direction::Up), None);
}

#[test]
fn resizing_moves_the_boundary_within_the_pair() {
    let ratio = |tree: &Node<u32>| {
        let [first, second] = shares(tree)[..] else {
            panic!("two children");
        };
        first / (first + second)
    };
    let mut tree = Node::Leaf(1);
    tree.split(1, 2, Direction::Right);
    tree.resize(&[], 0, 0.25, 1000.);
    assert!((ratio(&tree) - 0.25).abs() < 1e-6);

    // A leaf keeps 160 px side by side, and a tenth of the pair.
    tree.resize(&[], 0, 0., 1000.);
    assert!((ratio(&tree) - 0.16).abs() < 1e-6, "{}", ratio(&tree));
    tree.resize(&[], 0, 1., 4000.);
    assert!((ratio(&tree) - 0.9).abs() < 1e-6, "kept a tenth");
    // Too narrow for both: half each.
    tree.resize(&[], 0, 0.2, 300.);
    assert!((ratio(&tree) - 0.5).abs() < 1e-6);

    // Above and below, 120 px, and a column of two leaves needs both and the divider.
    let mut tree = Node::Leaf(1);
    tree.split(1, 2, Direction::Down);
    tree.split(2, 3, Direction::Right);
    tree.split(1, 4, Direction::Right);
    tree.resize(&[], 0, 0., 1000.);
    assert!((ratio(&tree) - 0.12).abs() < 1e-6, "{}", ratio(&tree));
    let mut column = Node::Leaf(1);
    column.split(1, 2, Direction::Right);
    column.split(2, 3, Direction::Down);
    column.split(3, 4, Direction::Down);
    column.resize(&[], 0, 1., 1000.);
    assert!((ratio(&column) - 0.84).abs() < 1e-6, "{}", ratio(&column));
    column.resize(&[], 1, 0.5, 1000.);
    column.resize(&[7], 0, 0.5, 1000.);
    column.resize(&[], 0, 0.5, 0.);
}
