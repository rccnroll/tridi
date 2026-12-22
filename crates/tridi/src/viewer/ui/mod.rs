//! What shows over the scene and what a user can do to it: the legend and
//! the keys, on or off, here; the color picker in `picker`.

// ======================================== Sub-modules ======================================== {{{

pub(crate) mod picker;

// }}}

// ========================================== Panels =========================================== {{{

/// What shows over the scene.
#[derive(Debug, Default)]
pub(crate) struct Panels {
    /// I: the legend, on from the start with several files
    pub(crate) legend: bool,
    /// ? or F1: the keys
    pub(crate) help: bool,
}

/// One thing a user can do to the panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelAction {
    /// I: the legend
    Legend,
    /// ? or F1: the keys
    Help,
}

/// Does what `a` says on the panels.
pub(crate) fn act(panels: &mut Panels, a: PanelAction) {
    match a {
        PanelAction::Legend => panels.legend = !panels.legend,
        PanelAction::Help => panels.help = !panels.help,
    }
}

// }}}
