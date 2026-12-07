//! The room right of the sidebar (#201), as the reference's `RightSideLayout`: the thread, the
//! file pane and the right-side drawer.
//!
//! The thread keeps at least `MIN_THREAD_WIDTH`, and the file pane needs `MIN_FILE_PANE_WIDTH` to
//! show, unless it is zoomed. When the window is too narrow, the drawer hides first and then the
//! file pane, and both come back when they fit (`fit_to_window_width`, `close_surfaces_to_fit`).
//! Dragging the divider between the thread and the pane sets the thread's width; a pane left
//! narrower than `FOLD_BELOW` folds into the rail (`resize_thread`).

/// The narrowest the thread gets beside the file pane, in pixels.
pub const MIN_THREAD_WIDTH: f32 = 360.;
/// The narrowest the file pane shows, in pixels.
pub const MIN_FILE_PANE_WIDTH: f32 = 360.;
/// A drag of the divider that leaves the file pane narrower than this folds it, in pixels.
pub const FOLD_BELOW: f32 = 216.;
/// The width of the rail of a folded file pane, in pixels.
pub const RAIL_WIDTH: f32 = 12.;

/// What shows right of the sidebar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surfaces {
    pub drawer_width: Option<f32>,
    pub file_pane: bool,
}

/// What the room fits, as the reference's `fit_to_window_width`: the drawer hides first, then the
/// file pane; a zoomed pane hides the thread and always shows.
pub fn fit(room: f32, drawer: Option<f32>, file_pane: bool, zoomed: bool, rail: bool) -> Surfaces {
    let needed = MIN_THREAD_WIDTH
        + if file_pane && !zoomed {
            MIN_FILE_PANE_WIDTH
        } else if rail {
            RAIL_WIDTH
        } else {
            0.
        };
    let available = room - needed;
    Surfaces {
        drawer_width: drawer
            .filter(|_| available >= crate::right_drawer::MIN_WIDTH)
            .map(|width| width.min(available)),
        file_pane: file_pane && (zoomed || available >= 0.),
    }
}

/// A drag of the divider between the thread and the file pane, as the reference's
/// `resize_thread`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThreadResize {
    /// The thread's width, between `MIN_THREAD_WIDTH` and what leaves the pane its minimum.
    pub width: f32,
    /// Whether the pane is left narrower than `FOLD_BELOW`, and so folds.
    pub folds: bool,
}

/// The thread's width for the divider at `pointer` pixels from the thread's left edge, with
/// `room` pixels for the thread and the pane.
pub fn resize_thread(pointer: f32, room: f32) -> ThreadResize {
    ThreadResize {
        width: thread_width(pointer, room),
        folds: room - pointer < FOLD_BELOW,
    }
}

/// The thread's width a saved one gives in `room` pixels for the thread and the pane.
pub fn thread_width(saved: f32, room: f32) -> f32 {
    saved.clamp(
        MIN_THREAD_WIDTH,
        (room - MIN_FILE_PANE_WIDTH).max(MIN_THREAD_WIDTH),
    )
}

#[cfg(test)]
mod tests {
    use super::{Surfaces, fit, resize_thread, thread_width};

    #[test]
    fn the_drawer_hides_first_and_the_pane_next() {
        let both = Surfaces {
            drawer_width: Some(260.),
            file_pane: true,
        };
        assert_eq!(fit(1000., Some(260.), true, false, false), both);
        assert_eq!(
            fit(920., Some(600.), true, false, false),
            Surfaces {
                drawer_width: Some(200.),
                file_pane: true
            }
        );
        assert_eq!(
            fit(880., Some(260.), true, false, false),
            Surfaces {
                drawer_width: None,
                file_pane: true
            }
        );
        assert_eq!(
            fit(700., Some(260.), true, false, false),
            Surfaces {
                drawer_width: None,
                file_pane: false
            }
        );
        assert_eq!(
            fit(500., Some(260.), true, true, false),
            Surfaces {
                drawer_width: None,
                file_pane: true
            },
            "zoomed, the pane needs no thread beside it"
        );
        assert_eq!(
            fit(400., Some(260.), false, false, true),
            Surfaces {
                drawer_width: None,
                file_pane: false
            }
        );
    }

    #[test]
    fn the_divider_keeps_both_minimums_and_folds_a_narrow_pane() {
        let resize = resize_thread(100., 1000.);
        assert!((resize.width - 360.).abs() < f32::EPSILON);
        assert!(!resize.folds);
        let resize = resize_thread(700., 1000.);
        assert!(
            (resize.width - 640.).abs() < f32::EPSILON,
            "the pane keeps 360"
        );
        assert!(!resize.folds, "the pane would have 300");
        assert!(resize_thread(790., 1000.).folds, "the pane would have 210");
        assert!((thread_width(900., 1000.) - 640.).abs() < f32::EPSILON);
        assert!((thread_width(10., 1000.) - 360.).abs() < f32::EPSILON);
    }
}
