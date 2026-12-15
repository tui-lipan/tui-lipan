//! Where the images of a paint go.
//!
//! A paint is told beforehand ([`RenderContext::images`]) and, once it ends, has left there what it
//! made of them: for a terminal, the native graphics scene its backend presents with the cells; for
//! a capture, the pictures it drew; for a host that draws images itself, where they all go.
//!
//! [`RenderContext::images`]: super::tree::RenderContext::images

#[cfg(feature = "image")]
use std::cell::{Cell, RefCell};
#[cfg(feature = "terminal-core-images")]
use std::collections::HashSet;
#[cfg(feature = "image")]
use std::rc::Rc;

#[cfg(feature = "terminal-core-images")]
use crate::core::node::NodeId;
use crate::host::PixelSize;

#[cfg(feature = "image")]
use super::renderers::image::RecordedScene;
#[cfg(feature = "terminal-core-images")]
use super::renderers::image::{CaptureImageDraw, CommittedPlans, DesiredScene};

/// See the [module](self).
#[derive(Clone, Default)]
pub(crate) struct ImageTarget {
    #[cfg(feature = "image")]
    to: ImagesTo,
}

#[cfg(feature = "image")]
#[derive(Clone)]
#[cfg_attr(not(feature = "terminal-core-images"), derive(Default))]
enum ImagesTo {
    #[cfg(feature = "terminal-core-images")]
    Terminal(TerminalTarget),
    /// A terminal whose images are cells.
    #[cfg(not(feature = "terminal-core-images"))]
    #[default]
    Terminal,
    #[cfg(feature = "terminal-core-images")]
    Capture(Rc<RefCell<Vec<CaptureImageDraw>>>),
    Host(HostTarget),
}

/// A host that draws images itself, and what paints recorded for it.
#[cfg(feature = "image")]
#[derive(Clone)]
struct HostTarget {
    cell: PixelSize,
    recorded: Rc<RefCell<Vec<RecordedScene>>>,
    deferred: Rc<Cell<bool>>,
}

#[cfg(feature = "terminal-core-images")]
impl Default for ImagesTo {
    fn default() -> Self {
        Self::Terminal(TerminalTarget::default())
    }
}

/// A terminal's side of a paint. The default belongs to no terminal, and what is left there goes
/// nowhere.
#[cfg(feature = "terminal-core-images")]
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
#[cfg(feature = "terminal-core-images")]
#[derive(Default)]
struct TerminalLink {
    scene: RefCell<Option<DesiredScene>>,
    /// A partial paint kept a terminal's committed images instead of presenting its current ones.
    deferred: Cell<bool>,
}

#[cfg(feature = "terminal-core-images")]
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

    /// A patch can move or retire a placement without changing any text.
    pub(crate) fn has_scene(&self) -> bool {
        self.link.scene.borrow().is_some()
    }

    pub(crate) fn has_placements(&self) -> bool {
        self.link
            .scene
            .borrow()
            .as_ref()
            .is_some_and(DesiredScene::has_placements)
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
    #[cfg(feature = "terminal-core-images")]
    pub(crate) fn terminal(target: TerminalTarget) -> Self {
        Self {
            to: ImagesTo::Terminal(target),
        }
    }

    /// Record where images go, for a host with cells of `cell` pixels that draws them itself. Read
    /// them with [`Self::take_recorded`].
    #[cfg_attr(not(feature = "image"), allow(unused_variables))]
    pub(crate) fn host(cell: PixelSize) -> Self {
        Self {
            #[cfg(feature = "image")]
            to: ImagesTo::Host(HostTarget {
                cell,
                recorded: Rc::default(),
                deferred: Rc::default(),
            }),
        }
    }

    /// The cell size of a host that draws images itself.
    #[cfg(feature = "image")]
    pub(crate) fn host_cell(&self) -> Option<PixelSize> {
        match &self.to {
            ImagesTo::Host(host) => Some(host.cell),
            _ => None,
        }
    }

    /// Whether a host draws the images itself.
    pub(crate) fn is_host(&self) -> bool {
        #[cfg(feature = "image")]
        {
            self.host_cell().is_some()
        }
        #[cfg(not(feature = "image"))]
        {
            false
        }
    }

    #[cfg(feature = "image")]
    pub(crate) fn finish_host(&self, scene: RecordedScene) {
        if let ImagesTo::Host(host) = &self.to {
            host.recorded.borrow_mut().push(scene);
        }
    }

    /// What paints recorded for a host since the last call, in order.
    #[cfg(feature = "image")]
    pub(crate) fn take_recorded(&self) -> Vec<RecordedScene> {
        match &self.to {
            ImagesTo::Host(host) => host.recorded.take(),
            _ => Vec::new(),
        }
    }

    /// Record pictures instead of encoding them for a host. Read them with [`Self::captured`].
    pub(crate) fn capture() -> Self {
        #[cfg(feature = "terminal-core-images")]
        {
            Self {
                to: ImagesTo::Capture(Rc::default()),
            }
        }
        // Without terminal images, a capture's images are its cells.
        #[cfg(not(feature = "terminal-core-images"))]
        {
            Self::default()
        }
    }

    #[cfg(feature = "terminal-core-images")]
    pub(crate) fn as_terminal(&self) -> Option<&TerminalTarget> {
        match &self.to {
            ImagesTo::Terminal(target) => Some(target),
            ImagesTo::Capture(_) | ImagesTo::Host(_) => None,
        }
    }

    /// Say which terminals still exist.
    #[cfg(feature = "terminal-core-images")]
    pub(crate) fn with_alive_owners(mut self, owners: HashSet<NodeId>) -> Self {
        if let ImagesTo::Terminal(target) = &mut self.to {
            target.alive_owners = Some(Rc::new(owners));
        }
        self
    }

    /// Paint again without native placement: the terminal could not be prepared for it.
    #[cfg(feature = "terminal-core-images")]
    pub(crate) fn compose_only(&self) {
        if let Some(target) = self.as_terminal() {
            target.composed_only.set(true);
        }
    }

    /// Ask for a complete paint: a partial one could not present an image as it is now.
    #[cfg(feature = "image")]
    pub(crate) fn defer(&self) {
        if let ImagesTo::Host(host) = &self.to {
            host.deferred.set(true);
        }
    }

    /// Whether a partial paint since the last call left images as they were. The runner answers
    /// with a complete paint, so they cannot wait for unrelated input or a layout change.
    #[cfg(feature = "image")]
    pub(crate) fn take_deferred(&self) -> bool {
        match &self.to {
            #[cfg(feature = "terminal-core-images")]
            ImagesTo::Terminal(target) => target.link.deferred.replace(false),
            ImagesTo::Host(host) => host.deferred.replace(false),
            _ => false,
        }
    }

    #[cfg(feature = "terminal-core-images")]
    pub(crate) fn finish_capture(&self, drawn: Vec<CaptureImageDraw>) {
        if let ImagesTo::Capture(captured) = &self.to {
            captured.replace(drawn);
        }
    }

    /// The pictures a capture drew, once.
    #[cfg(feature = "terminal-core-images")]
    pub(crate) fn captured(&self) -> Vec<CaptureImageDraw> {
        match &self.to {
            ImagesTo::Capture(captured) => captured.take(),
            ImagesTo::Terminal(_) | ImagesTo::Host(_) => Vec::new(),
        }
    }

    #[cfg(feature = "terminal-core-images")]
    pub(crate) fn captures(&self) -> bool {
        matches!(self.to, ImagesTo::Capture(_))
    }
}
