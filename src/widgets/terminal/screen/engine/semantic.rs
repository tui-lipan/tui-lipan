#[cfg(test)]
use super::EngineObserver;
#[cfg(feature = "terminal")]
pub(super) use lipan_vt::integration::semantic::*;
#[cfg(all(test, not(feature = "terminal")))]
use lipan_vt::integration::semantic::{ProgramModes, SemanticParser, advance_until_anchor};

/// Drives a [`SemanticObserver`](crate::widgets::terminal::osc::SemanticObserver) directly, for
/// tests of the observer itself.
#[cfg(test)]
pub(in crate::widgets::terminal) struct SemanticTestDriver(SemanticParser);

#[cfg(test)]
impl SemanticTestDriver {
    pub(in crate::widgets::terminal) fn new() -> Self {
        Self(SemanticParser::default())
    }

    pub(in crate::widgets::terminal) fn advance(
        &mut self,
        observer: &mut crate::widgets::terminal::osc::SemanticObserver,
        bytes: &[u8],
    ) {
        struct Forward<'a>(&'a mut crate::widgets::terminal::osc::SemanticObserver);
        impl EngineObserver for Forward<'_> {
            type Anchor = NoAnchor;
            fn respond(&mut self, _reply: Vec<u8>) {}
            fn grid_step(&mut self, _step: super::GridStep) {}
            fn osc(&mut self, params: &[&[u8]]) {
                self.0.osc(params);
            }
            fn xtversion_query(&mut self) {
                self.0.xtversion_query();
            }
            fn pointer_reset(&mut self) {
                self.0.pointer_reset();
            }
            fn alternate_screen(&mut self, active: bool) {
                self.0.alternate_screen(active);
            }
            fn ordered_reply(&mut self, _reply: Vec<u8>) {}
            fn wants_anchor(&self) -> bool {
                false
            }
            fn take_anchor(&mut self) -> Option<NoAnchor> {
                None
            }
            fn anchor(&mut self, _anchor: NoAnchor, _cursor: Option<super::CursorAnchor>) {}
        }
        enum NoAnchor {}
        impl super::EngineAnchor for NoAnchor {
            fn kind(&self) -> super::AnchorKind {
                match *self {}
            }
        }
        advance_until_anchor(
            &mut self.0,
            &mut Forward(observer),
            None,
            &mut ProgramModes::default(),
            bytes,
        );
    }
}
