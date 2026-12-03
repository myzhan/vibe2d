use vibe_test::{GameHarness, LaunchOptions};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a headless game and requires a wgpu adapter"]
async fn jumps_through_platform_and_lands_on_top() -> anyhow::Result<()> {
    let mut game = GameHarness::launch_with(
        LaunchOptions::new("platformer", 9235)
            .without_default_features()
            .with_features(&["vdp"]),
    )
    .await?;
    assert_eq!(game.engine_info().await?["headless"], true);
    game.client.pause().await?;
    let start = game.client.inspect().await?;
    assert_eq!(start["grounded"], true);
    assert_eq!(start["y"].as_f64(), Some(148.0));

    game.client.simulate_key_tap("Space").await?;
    game.client.step_and_wait(26).await?;
    let airborne = game.client.inspect().await?;
    let y = airborne["y"].as_f64().expect("player y");
    assert!(y < 84.0, "player did not pass through platform: {airborne}");
    assert_eq!(airborne["grounded"], false);

    game.client.step_and_wait(45).await?;
    let landed = game.client.inspect().await?;
    assert_eq!(landed["y"].as_f64(), Some(84.0));
    assert_eq!(landed["grounded"], true);
    Ok(())
}
