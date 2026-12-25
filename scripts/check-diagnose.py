#!/usr/bin/env python3
"""Exercise lipan diagnose with real, isolated processes on Unix.

    cargo build -p lipan-cli
    python3 -B scripts/check-diagnose.py target/debug/lipan
"""

import json

import cli_smoke as common

PACKAGE = "lipan-diagnose-smoke"

# Below 30 columns two buttons cover each other. At 35, Save gets only
# one column. At 48 both buttons fit and the form is usable.
APP = """\
use tui_lipan::prelude::*;

struct Settings;

impl Component for Settings {
    type Properties = ();
    type State = usize;
    type Message = ();
    fn create_state(&self, _: &()) -> usize {
        0
    }

    fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
        ctx.state += 1;
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let save = Button::new("Save")
            .width(Length::Px(14))
            .on_click(ctx.link().callback(|_| ()))
            .automation_id("save");
        let cancel = Button::new("Cancel")
            .width(Length::Px(34))
            .on_click(ctx.link().callback(|_| ()))
            .automation_id(if ctx.viewport().w == 12 { "save" } else { "cancel" });
        let buttons: Element = if ctx.viewport().w < 30 {
            ZStack::new().child(cancel).child(save).into()
        } else {
            HStack::new()
                .height(Length::Px(3))
                .child(cancel)
                .child(save)
                .into()
        };
        VStack::new()
            .child(Text::new(format!("Saved {}", ctx.state)).automation_id("count"))
            .child(
                Input::new("private-value")
                    .mask(Some('*'))
                    .automation_id("password"),
            )
            .child(buttons)
            .into()
    }
}
fn main() -> tui_lipan::Result<()> {
    App::new().mount(Settings).run()
}
"""


def exercise(cli, app, env):
    def diagnose(*args, success):
        stdout = common.run(
            [cli, "diagnose", "--json", "--features", "tui-lipan/devtools", *args],
            app, env, status=0 if success else 1,
        )
        assert "private-value" not in stdout, stdout
        result = json.loads(stdout)
        assert result["ok"] is success and result["version"] == 1, result
        return {run["viewport"]: run for run in result["runs"]}

    runs = diagnose("--sweep", "20..48:5x12", "--strict", success=False)
    assert list(runs) == ["20x12", "25x12", "30x12", "35x12", "40x12", "45x12", "48x12"]
    assert any(i["id"] in {"cancel", "save"} for i in runs["20x12"]["issues"]), runs
    assert any(i["id"] == "save" for i in runs["35x12"]["issues"]), runs
    assert runs["48x12"]["ok"] and not runs["48x12"]["issues"], runs
    print("ok: overlap, narrow button, clean endpoint and private input")

    duplicate = diagnose("--viewport", "12x12", success=False)["12x12"]
    assert duplicate["issues"][0]["code"] == "duplicate_automation_id", duplicate
    assert duplicate["issues"][0]["id"] == "save", duplicate
    scenario = app / "save.yaml"
    scenario.write_text("version: 1\nviewport: 12x12\nsteps:\n  - expect: { id: save, min_width: 1 }\n")
    failed = json.loads(common.run(
        [cli, "verify", "--json", "--scenario", scenario], app, env, status=1,
    ))
    failure = failed["runs"][0]["failure"]
    assert failure["code"] == "DUPLICATE_AUTOMATION_ID", failure
    assert failure["duplicate_ids"] == ["save"], failure

    scenario.write_text("version: 1\nsteps:\n  - act: 'focus:#save; resize:80x24'\n")
    assert not diagnose("--scenario", scenario, "--sweep", "35..55:10x12", success=False)
    print("ok: duplicate IDs identified and recorded resizes rejected")

    scenario.write_text("""\
version: 1
viewport: 80x24
steps:
  - act: 'focus:#save; key:Enter'
  - expect: { id: count, text_contains: "Saved 1" }
  - expect: { id: save, min_width: 12 }
""")
    runs = diagnose("--scenario", scenario, "--sweep", "35..55:10x12", success=False)
    assert list(runs) == ["35x12", "45x12", "55x12"]
    assert "step 3" in runs["35x12"]["error"] and runs["35x12"]["issues"], runs
    assert not runs["45x12"]["ok"] and runs["55x12"]["ok"], runs
    print("ok: scenario state starts fresh, failing frame inspected and sweep continues")


def check(cli, root):
    env = common.private_env(root / "home")
    with common.throwaway_app(root / "app", PACKAGE, APP, env) as app:
        exercise(cli, app, env)


if __name__ == "__main__":
    common.main(check)
