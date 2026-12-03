use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use vibe_test::{GameHarness, LaunchOptions, VdpClient};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scenario {
    package: String,
    port: u16,
    #[serde(default)]
    no_default_features: bool,
    #[serde(default)]
    features: Vec<String>,
    #[serde(default)]
    setup: Vec<Rpc>,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rpc {
    method: String,
    #[serde(default = "empty_params")]
    params: Value,
}

fn empty_params() -> Value {
    json!({})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    frame: u32,
    #[serde(default)]
    inputs: Vec<Value>,
    #[serde(default)]
    assertions: Vec<Assertion>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assertion {
    pointer: String,
    expect: Expectation,
}

#[derive(Deserialize)]
#[serde(tag = "op", content = "value", rename_all = "snake_case")]
enum Expectation {
    Equals(Value),
    LessThan(f64),
    GreaterThan(f64),
}

impl Assertion {
    fn check(&self, state: &Value) -> Result<()> {
        let actual = state
            .pointer(&self.pointer)
            .with_context(|| format!("{} is missing from game state", self.pointer))?;
        let (matches, expected) = match &self.expect {
            Expectation::Equals(expected) => (actual == expected, format!("= {expected}")),
            Expectation::LessThan(expected) => (
                actual.as_f64().is_some_and(|value| value < *expected),
                format!("< {expected}"),
            ),
            Expectation::GreaterThan(expected) => (
                actual.as_f64().is_some_and(|value| value > *expected),
                format!("> {expected}"),
            ),
        };
        ensure!(
            matches,
            "{} expected {expected}, got {actual}",
            self.pointer
        );
        Ok(())
    }
}

impl Scenario {
    fn validate(&self) -> Result<()> {
        ensure!(!self.package.trim().is_empty(), "package must not be empty");
        ensure!(
            self.port != 0,
            "port must match the game's configured VDP port"
        );
        ensure!(!self.steps.is_empty(), "scenario must contain a step");
        let mut last_frame = 0;
        for step in &self.steps {
            ensure!(
                step.frame > last_frame,
                "frame {} must be positive and greater than frame {last_frame}",
                step.frame
            );
            for input in &step.inputs {
                ensure!(
                    input.is_object(),
                    "input at frame {} must be a VDP input object",
                    step.frame
                );
            }
            for assertion in &step.assertions {
                let pointer = &assertion.pointer;
                ensure!(
                    valid_pointer(pointer),
                    "invalid JSON Pointer {pointer:?} at frame {}",
                    step.frame
                );
            }
            last_frame = step.frame;
        }
        Ok(())
    }
}

fn valid_pointer(pointer: &str) -> bool {
    (pointer.is_empty() || pointer.starts_with('/'))
        && pointer
            .split('~')
            .skip(1)
            .all(|token| token.starts_with(['0', '1']))
}

pub(crate) async fn run(file: &Path, artifacts_dir: &Path, window: bool) -> Result<()> {
    let scenario: Scenario = serde_yaml::from_str(
        &std::fs::read_to_string(file).with_context(|| format!("read {}", file.display()))?,
    )
    .with_context(|| format!("parse {}", file.display()))?;
    scenario
        .validate()
        .with_context(|| format!("validate {}", file.display()))?;
    let features: Vec<_> = scenario.features.iter().map(String::as_str).collect();
    let mut options = LaunchOptions::new(&scenario.package, scenario.port).with_features(&features);
    if scenario.no_default_features {
        options = options.without_default_features();
    }
    if window {
        options = options.with_window();
    }
    let mut game = GameHarness::launch_with(options).await?;
    game.pause().await?;
    for rpc in &scenario.setup {
        game.call_ok(&rpc.method, rpc.params.clone())
            .await
            .with_context(|| format!("scenario setup {}", rpc.method))?;
    }

    let mut frame = 0;
    let mut assertions_checked = 0;
    for step in scenario.steps {
        // Advance to the frame immediately before this checkpoint. Queue
        // each input using the strict single-input RPC so typos fail here.
        let mut skipped = step.frame - frame - 1;
        while skipped != 0 {
            let frames = skipped.min(240);
            game.call_ok("engine.stepAndInspect", json!({"frames": frames}))
                .await
                .with_context(|| format!("advance from frame {frame} by {frames} frames"))?;
            frame += frames;
            skipped -= frames;
        }
        frame = step.frame;
        for input in step.inputs {
            game.call_ok("engine.simulateInput", input)
                .await
                .with_context(|| format!("queue input for frame {frame}"))?;
        }
        let state = game
            .call_ok("engine.stepAndInspect", json!({"frames": 1}))
            .await
            .with_context(|| format!("step frame {frame}"))?;
        for assertion in &step.assertions {
            if let Err(error) = assertion.check(&state) {
                let artifact = save_screenshot(&mut game, artifacts_dir, frame).await;
                let details = match artifact {
                    Ok(path) => format!("screenshot {}", path.display()),
                    Err(error) => format!("screenshot unavailable ({error:#})"),
                };
                bail!(
                    "{} failed at frame {frame}: {error:#}\n{details}",
                    file.display()
                );
            }
            assertions_checked += 1;
        }
    }
    println!(
        "{} passed through frame {frame} ({assertions_checked} assertions)",
        file.display()
    );
    Ok(())
}

async fn save_screenshot(game: &mut VdpClient, directory: &Path, frame: u32) -> Result<PathBuf> {
    std::fs::create_dir_all(directory)?;
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path = directory.canonicalize()?.join(format!(
        "frame-{frame}-{}-{timestamp}.png",
        std::process::id()
    ));
    let screenshot = path.to_str().context("screenshot path must be UTF-8")?;
    game.call_ok("engine.setRendering", json!({"enabled": true}))
        .await?;
    game.call_ok("game.screenshot", json!({"path": screenshot}))
        .await?;
    // Desktop VDP acknowledges a queued capture. Wait for the PNG encoder
    // to finish before the harness terminates the game process.
    const PNG_END: &[u8] = b"\0\0\0\0IEND\xaeB\x60\x82";
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if std::fs::read(&path).is_ok_and(|bytes| bytes.ends_with(PNG_END)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .context("timed out waiting for the game to write the PNG")?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assertions_distinguish_null_and_missing_and_support_escaped_keys() {
        let state = json!({"bird": [{"velocity/y": -4.0}], "unset": null});
        let assertion = Assertion {
            pointer: "/bird/0/velocity~1y".into(),
            expect: Expectation::LessThan(0.0),
        };
        assert!(assertion.check(&state).is_ok());
        let mut assertion = Assertion {
            pointer: "/unset".into(),
            expect: Expectation::Equals(Value::Null),
        };
        assert!(assertion.check(&state).is_ok());
        assertion.pointer = "/missing".into();
        assert!(assertion.check(&state).is_err());
    }

    #[test]
    fn scenarios_use_increasing_positive_frame_numbers() {
        let mut scenario: Scenario = serde_yaml::from_str(
            r#"
package: flappy-bird
port: 9229
steps:
  - frame: 1
    inputs:
      - { key: Space, action: tap }
    assertions:
      - pointer: /bird/vy
        expect: { op: less_than, value: 0 }
  - frame: 8
"#,
        )
        .unwrap();
        assert!(scenario.validate().is_ok());
        scenario.steps[1].frame = scenario.steps[0].frame;
        assert!(scenario.validate().is_err());
    }
}
