//! The file pane's splits (#201).
//!
//! A tree of leaves, as the reference's `FilePaneLayoutNode` (`PaneNode`, `PaneLeaf`). A split
//! lays its children along one axis, each with its share of the room; a leaf is one pane of tabs,
//! named by an id the owner gives.

/// How a split lays out its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// Side by side, left to right.
    Horizontal,
    /// One above the other, top to bottom.
    Vertical,
}

/// Where a new split goes, or where the focus moves, from a leaf.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub const fn axis(self) -> Axis {
        match self {
            Self::Left | Self::Right => Axis::Horizontal,
            Self::Up | Self::Down => Axis::Vertical,
        }
    }

    /// Whether the new leaf goes before the leaf it splits.
    const fn before(self) -> bool {
        matches!(self, Self::Left | Self::Up)
    }
}

/// A node of the tree.
#[derive(Debug, Clone, PartialEq)]
pub enum Node<L> {
    Leaf(L),
    Split {
        axis: Axis,
        /// The children, each with its share of the room, in order.
        children: Vec<(Self, f32)>,
    },
}

/// A rectangle in the unit square the tree fills.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    const UNIT: Self = Self {
        x: 0.,
        y: 0.,
        width: 1.,
        height: 1.,
    };

    /// Whether the point is in the rectangle or on its border, so that a point on the line
    /// between two leaves finds the first of them.
    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.width && y >= self.y && y <= self.y + self.height
    }

    fn center(self) -> (f32, f32) {
        (self.x + self.width / 2., self.y + self.height / 2.)
    }
}

/// The smallest share of a pair of children one keeps while the person drags the handle, as the
/// reference's ratio between 0.1 and 0.9.
pub const MIN_SHARE: f32 = 0.1;
/// The smallest width of a leaf side by side with another, in pixels, as the reference's.
pub const MIN_LEAF_WIDTH: f32 = 160.;
/// The smallest height of a leaf above or below another, in pixels, as the reference's.
pub const MIN_LEAF_HEIGHT: f32 = 120.;

impl<L: Copy + PartialEq> Node<L> {
    /// The leaves, left to right and top to bottom.
    pub fn leaves(&self) -> Vec<L> {
        let mut leaves = Vec::new();
        self.collect(&mut leaves);
        leaves
    }

    fn collect(&self, leaves: &mut Vec<L>) {
        match self {
            Self::Leaf(leaf) => leaves.push(*leaf),
            Self::Split { children, .. } => {
                for (child, _) in children {
                    child.collect(leaves);
                }
            }
        }
    }

    /// Puts the new leaf beside the leaf, in the direction; a split along the same axis takes it
    /// as a sibling, which gets half of the leaf's room. False when the tree has no such leaf.
    pub fn split(&mut self, leaf: L, new: L, direction: Direction) -> bool {
        let axis = direction.axis();
        match self {
            Self::Leaf(current) if *current == leaf => {
                let pair = if direction.before() {
                    vec![(Self::Leaf(new), 1.), (Self::Leaf(leaf), 1.)]
                } else {
                    vec![(Self::Leaf(leaf), 1.), (Self::Leaf(new), 1.)]
                };
                *self = Self::Split {
                    axis,
                    children: pair,
                };
                true
            }
            Self::Leaf(_) => false,
            Self::Split {
                axis: own,
                children,
            } => {
                if *own == axis
                    && let Some(index) = children
                        .iter()
                        .position(|(child, _)| *child == Self::Leaf(leaf))
                {
                    let half = children[index].1 / 2.;
                    children[index].1 = half;
                    let at = if direction.before() { index } else { index + 1 };
                    children.insert(at, (Self::Leaf(new), half));
                    return true;
                }
                children
                    .iter_mut()
                    .any(|(child, _)| child.split(leaf, new, direction))
            }
        }
    }

    /// Takes the leaf out; its room goes to its siblings, and a split left with one child gives
    /// way to it. Gives the first leaf of the child that was next to it, which takes the focus, as
    /// the reference's `remove_pane_leaf`; none when the leaf is the root, or not in the tree.
    pub fn remove(&mut self, leaf: L) -> Option<L> {
        let Self::Split { axis, children } = self else {
            return None;
        };
        let next = if let Some(index) = children
            .iter()
            .position(|(child, _)| *child == Self::Leaf(leaf))
        {
            children.remove(index);
            let (child, _) = children.get(index).or_else(|| children.last())?;
            child.first_leaf()
        } else {
            children
                .iter_mut()
                .find_map(|(child, _)| child.remove(leaf))?
        };
        if children.len() == 1 {
            let (only, _) = children.remove(0);
            *self = only;
        } else {
            let axis = *axis;
            flatten(axis, children);
        }
        Some(next)
    }

    fn first_leaf(&self) -> L {
        match self {
            Self::Leaf(leaf) => *leaf,
            Self::Split { children, .. } => children[0].0.first_leaf(),
        }
    }

    /// Each leaf's rectangle in the unit square.
    pub fn rects(&self) -> Vec<(L, Rect)> {
        let mut rects = Vec::new();
        self.lay_out(Rect::UNIT, &mut rects);
        rects
    }

    fn lay_out(&self, rect: Rect, rects: &mut Vec<(L, Rect)>) {
        match self {
            Self::Leaf(leaf) => rects.push((*leaf, rect)),
            Self::Split { axis, children } => {
                let total: f32 = children.iter().map(|(_, share)| share).sum();
                let mut offset = 0.;
                for (child, share) in children {
                    let part = share / total;
                    let child_rect = match axis {
                        Axis::Horizontal => Rect {
                            x: rect.x + offset * rect.width,
                            width: part * rect.width,
                            ..rect
                        },
                        Axis::Vertical => Rect {
                            y: rect.y + offset * rect.height,
                            height: part * rect.height,
                            ..rect
                        },
                    };
                    child.lay_out(child_rect, rects);
                    offset += part;
                }
            }
        }
    }

    /// The leaf next to the leaf in the direction: the one just past its edge, level with its
    /// center. None at the edge of the tree.
    pub fn neighbor(&self, leaf: L, direction: Direction) -> Option<L> {
        const STEP: f32 = 1e-3;
        let rects = self.rects();
        let (_, from) = rects.iter().find(|(current, _)| *current == leaf)?;
        let (x, y) = from.center();
        let (x, y) = match direction {
            Direction::Left => (from.x - STEP, y),
            Direction::Right => (from.x + from.width + STEP, y),
            Direction::Up => (x, from.y - STEP),
            Direction::Down => (x, from.y + from.height + STEP),
        };
        rects
            .iter()
            .find(|(_, rect)| rect.contains(x, y))
            .map(|(leaf, _)| *leaf)
    }

    /// The split at the path (indices of children from the root).
    pub fn split_at_mut(&mut self, path: &[usize]) -> Option<(Axis, &mut Vec<(Self, f32)>)> {
        let Self::Split { axis, children } = self else {
            return None;
        };
        match path.split_first() {
            None => Some((*axis, children)),
            Some((first, rest)) => children.get_mut(*first)?.0.split_at_mut(rest),
        }
    }

    /// Moves the boundary after the split's child at the index to the fraction of the split's
    /// length, in pixels, as the reference's drag of `file-pane-split-handle`: each side keeps its
    /// leaves' minimum size (`MIN_LEAF_WIDTH`, `MIN_LEAF_HEIGHT`) and at least `MIN_SHARE` of the
    /// pair; when both cannot, the pair splits in half.
    pub fn resize(&mut self, path: &[usize], index: usize, at: f32, length: f32) {
        let Some((axis, children)) = self.split_at_mut(path) else {
            return;
        };
        if index + 1 >= children.len() || length <= 0. {
            return;
        }
        let total: f32 = children.iter().map(|(_, share)| share).sum();
        let before: f32 = children[..index].iter().map(|(_, share)| share).sum();
        let pair = children[index].1 + children[index + 1].1;
        let per_pixel = total / length;
        let low = (children[index].0.min_extent(axis) * per_pixel).max(MIN_SHARE * pair);
        let high = children[index + 1]
            .0
            .min_extent(axis)
            .mul_add(-per_pixel, pair)
            .min((1. - MIN_SHARE) * pair);
        let first = if low > high {
            pair / 2.
        } else {
            at.mul_add(total, -before).clamp(low, high)
        };
        children[index].1 = first;
        children[index + 1].1 = pair - first;
    }

    /// The smallest length, in pixels, the node takes along the axis.
    fn min_extent(&self, axis: Axis) -> f32 {
        match self {
            Self::Leaf(_) => match axis {
                Axis::Horizontal => MIN_LEAF_WIDTH,
                Axis::Vertical => MIN_LEAF_HEIGHT,
            },
            Self::Split {
                axis: own,
                children,
            } => {
                let extents = children.iter().map(|(child, _)| child.min_extent(axis));
                if *own == axis {
                    #[expect(clippy::cast_precision_loss, reason = "a handful of children")]
                    let dividers = (children.len() - 1) as f32;
                    extents.sum::<f32>() + dividers
                } else {
                    extents.fold(0., f32::max)
                }
            }
        }
    }
}

/// Lifts the children of a child split along the same axis into its parent.
fn flatten<L>(axis: Axis, children: &mut Vec<(Node<L>, f32)>) {
    let mut flat = Vec::with_capacity(children.len());
    for (child, share) in children.drain(..) {
        match child {
            Node::Split {
                axis: own,
                children: inner,
            } if own == axis => {
                let total: f32 = inner.iter().map(|(_, part)| part).sum();
                flat.extend(
                    inner
                        .into_iter()
                        .map(|(node, part)| (node, share * part / total)),
                );
            }
            child => flat.push((child, share)),
        }
    }
    *children = flat;
}

#[cfg(test)]
mod tests {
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
}
