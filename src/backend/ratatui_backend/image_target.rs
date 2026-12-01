//! Where the images of a paint go.
//!
//! A paint is told beforehand ([`RenderContext::images`]) and, once it ends, has left there what it
//! made of them: for a terminal, the native graphics scene its backend presents with the cells; for
//! a capture, the pictures it drew.
//!
//! [`RenderContext::images`]: super::render::RenderContext::images

#[cfg(feature = "terminal-images")]
use std::cell::{Cell, RefCell};
#[cfg(feature = "terminal-images")]
use std::collections::HashSet;
#[cfg(feature = "terminal-images")]
use std::rc::Rc;

#[cfg(feature = "terminal-images")]
use crate::core::node::NodeId;

#[cfg(feature = "terminal-images")]
use super::renderers::image::{CaptureImageDraw, CommittedPlans, DesiredScene};

/// See the [module](self).
#[derive(Clone, Default)]
pub(crate) struct ImageTarget {
    #[cfg(feature = "terminal-images")]
    to: ImagesTo,
}

#[cfg(feature = "terminal-images")]
#[derive(Clone)]
enum ImagesTo {
    Terminal(TerminalTarget),
    Capture(Rc<RefCell<Vec<CaptureImageDraw>>>),
}

#[cfg(feature = "terminal-images")]
impl Default for ImagesTo {
    fn default() -> Self {
        Self::Terminal(TerminalTarget::default())
    }
}

/// A terminal's side of a paint. The default belongs to no terminal, and what is left there goes
/// nowhere.
#[cfg(feature = "terminal-images")]
#[derive(Clone, Default)]
pub(crate) struct TerminalTarget {
    link: Rc<TerminalLink>,
    /// What the terminal shows natively, for a paint of part of the frame.
    pub(crate) committed: Option<Rc<CommittedPlans>>,
    /// The terminals that still exist, for a paint of all of them.
    pub(crate) alive_owners: Option<Rc<HashSet<NodeId>>>,
    composed_only: Rc<Cell<bool>>,
}

/// What paints hand to the terminal backend that presents them.
#[cfg(feature = "terminal-images")]
#[derive(Default)]
struct TerminalLink {
    scene: RefCell<Option<DesiredScene>>,
    /// A partial paint kept a terminal's committed images instead of presenting its current ones.
    deferred: Cell<bool>,
}

#[cfg(feature = "terminal-images")]
impl TerminalTarget {
    /// Whether native placement is worth trying at all.
    pub(crate) fn native(&self) -> bool {
        !self.composed_only.get()
    }

    /// Leave the scene of a finished paint for [`Self::take_scene`].
    pub(crate) fn finish(&self, scene: DesiredScene, deferred: bool) {
        self.link.scene.replace(Some(scene));
        if deferred {
            self.link.deferred.set(true);
        }
    }

    /// The scene of the paint that just ended, once.
    pub(crate) fn take_scene(&self) -> Option<DesiredScene> {
        self.link.scene.take()
    }

    /// This terminal, for one draw.
    pub(crate) fn for_draw(&self) -> Self {
        Self {
            composed_only: Rc::default(),
            ..self.clone()
        }
    }

    /// This terminal, for a paint of part of a frame that otherwise shows `committed`.
    pub(crate) fn over(&self, committed: CommittedPlans) -> Self {
        Self {
            committed: Some(Rc::new(committed)),
            ..self.for_draw()
        }
    }
}

impl ImageTarget {
    #[cfg(feature = "terminal-images")]
    pub(crate) fn terminal(target: TerminalTarget) -> Self {
        Self {
            to: ImagesTo::Terminal(target),
        }
    }

    /// Record pictures instead of encoding them for a host. Read them with [`Self::captured`].
    pub(crate) fn capture() -> Self {
        Self {
            #[cfg(feature = "terminal-images")]
            to: ImagesTo::Capture(Rc::default()),
        }
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn as_terminal(&self) -> Option<&TerminalTarget> {
        match &self.to {
            ImagesTo::Terminal(target) => Some(target),
            ImagesTo::Capture(_) => None,
        }
    }

    /// Say which terminals still exist.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn with_alive_owners(mut self, owners: HashSet<NodeId>) -> Self {
        if let ImagesTo::Terminal(target) = &mut self.to {
            target.alive_owners = Some(Rc::new(owners));
        }
        self
    }

    /// Paint again without native placement: the terminal could not be prepared for it.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn compose_only(&self) {
        if let Some(target) = self.as_terminal() {
            target.composed_only.set(true);
        }
    }

    /// Whether a partial paint since the last call left a terminal's current images unpresented.
    /// The runner answers with a complete paint, so they cannot wait for unrelated input or a
    /// layout change.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn take_deferred(&self) -> bool {
        self.as_terminal()
            .is_some_and(|target| target.link.deferred.replace(false))
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn finish_capture(&self, drawn: Vec<CaptureImageDraw>) {
        if let ImagesTo::Capture(captured) = &self.to {
            captured.replace(drawn);
        }
    }

    /// The pictures a capture drew, once.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn captured(&self) -> Vec<CaptureImageDraw> {
        match &self.to {
            ImagesTo::Capture(captured) => captured.take(),
            ImagesTo::Terminal(_) => Vec::new(),
        }
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn captures(&self) -> bool {
        matches!(self.to, ImagesTo::Capture(_))
    }
}
