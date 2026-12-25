use tui_lipan::prelude::*;

use super::{PreviewHooks, PropControl, PropSpec, WidgetDemo, cycle_index};

/// Examples with one editable label and a choice of variants.
/// Keep the variant typed so the preview and copied snippet use the same value.
#[derive(Debug)]
pub(super) struct ChoiceDemo<T: 'static> {
    text_label: &'static str,
    initial: &'static str,
    text: String,
    choice_label: &'static str,
    labels: &'static [&'static str],
    values: &'static [T],
    selected: usize,
    reset_generation: u64,
    height: u16,
    build: fn(&str, T) -> Element,
    emit: fn(&str, T) -> String,
}

impl<T: Copy + std::fmt::Debug + 'static> ChoiceDemo<T> {
    pub(super) fn boxed<const N: usize>(
        (text_label, initial): (&'static str, &'static str),
        choice_label: &'static str,
        labels: &'static [&'static str; N],
        values: &'static [T; N],
        height: u16,
        build: fn(&str, T) -> Element,
        emit: fn(&str, T) -> String,
    ) -> Box<dyn WidgetDemo> {
        Box::new(Self {
            text_label,
            initial,
            text: initial.to_owned(),
            choice_label,
            labels,
            values,
            selected: 0,
            reset_generation: 0,
            height,
            build,
            emit,
        })
    }
}

impl<T: Copy + std::fmt::Debug> WidgetDemo for ChoiceDemo<T> {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "text",
                label: self.text_label,
                control: PropControl::Text(self.text.clone()),
            },
            PropSpec {
                id: "variant",
                label: self.choice_label,
                control: PropControl::Choice {
                    selected: self.selected,
                    options: self.labels,
                },
            },
        ]
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        if prop_id == "text" {
            self.text = value;
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "variant" {
            cycle_index(&mut self.selected, delta, self.values.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.cycle_choice("variant", 1);
    }

    fn preferred_preview_height(&self) -> u16 {
        self.height
    }

    fn reset(&mut self) {
        self.text = self.initial.to_owned();
        self.selected = 0;
        // Remount local state such as the recorder count and pan position.
        self.reset_generation += 1;
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let element = (self.build)(&self.text, self.values[self.selected]);
        if self.reset_generation == 0 {
            element
        } else {
            element.key(format!("sample-{}", self.reset_generation))
        }
    }

    fn emit_widget_code(&self) -> String {
        (self.emit)(&self.text, self.values[self.selected])
    }
}
