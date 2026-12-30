use super::*;

#[test]
fn wide_eq_lower_utf16_matches_case_insensitively() {
    let target = encode_lower_utf16("iRacingSim64DX11.exe");
    let mut wide = [0u16; 64];
    for (i, u) in "IRACINGSIM64DX11.EXE".encode_utf16().enumerate() {
        wide[i] = u;
    }
    assert!(wide_eq_lower_utf16(&wide, &target));
    wide[0] = b'X' as u16;
    assert!(!wide_eq_lower_utf16(&wide, &target));

    let unicode_target = encode_lower_utf16("über_sim.exe");
    let mut unicode_wide = [0u16; 64];
    for (i, u) in "ÜBER_SIM.EXE".encode_utf16().enumerate() {
        unicode_wide[i] = u;
    }
    assert!(wide_eq_lower_utf16(&unicode_wide, &unicode_target));
}

#[test]
fn split_hook_command_allows_quoted_ampersand_and_blocks_unquoted_shell_ops() {
    let parsed = split_hook_command(r#""C:\Tom & Jerry\tool.exe" --flag "a & b""#).unwrap();
    assert_eq!(parsed.0, r"C:\Tom & Jerry\tool.exe");
    assert_eq!(parsed.1, vec!["--flag", "a & b"]);

    let empty_arg = split_hook_command(r#"C:\tool.exe "" --flag"#).unwrap();
    assert_eq!(empty_arg.0, r"C:\tool.exe");
    assert_eq!(empty_arg.1, vec!["", "--flag"]);

    assert!(split_hook_command(r"C:\tool.exe & calc.exe").is_none());
    assert!(split_hook_command(r"C:\tool.exe | calc.exe").is_none());
    assert!(split_hook_command(r#""C:\unclosed.exe"#).is_none());
    assert!(has_unsafe_batch_chars("%COMSPEC%"));
    assert!(has_unsafe_batch_chars("a & b"));
    assert!(!has_unsafe_batch_chars("--profile=sim"));
}

#[test]
fn active_focus_action_transitions_correctly() {
    let now = Instant::now();
    let mut a = Active {
        exe: "cs2.exe".into(),
        exe_utf16_lower: encode_lower_utf16("cs2.exe"),
        exe_utf16_is_ascii: true,
        pid: 100,
        proc_handle: None,
        rule: Rule {
            restore_on_alt_tab: true,
            ..Default::default()
        },
        since: now,
        applies: 0,
        last_window_attempt: None,
        entered: true,
        manually_reverted: false,
        window_rule_failed: false,
        seen_focus: true,
        focus_state: false,
        focus_since: now,
        launch_grace_until: None,
        restore_failures: 0,
        restore_retry_at: None,
    };
    assert_eq!(
        active_focus_action(&a, false, true, now),
        Some(ActiveFocusAction::Restore)
    );
    a.entered = false;
    assert_eq!(
        active_focus_action(&a, true, true, now),
        Some(ActiveFocusAction::Reapply)
    );
    a.manually_reverted = true;
    assert_eq!(active_focus_action(&a, true, true, now), None);

    // Launched rule with restore_on_alt_tab that never gained focus restores after grace.
    a.manually_reverted = false;
    a.entered = true;
    a.seen_focus = false;
    a.launch_grace_until = Some(now + Duration::from_secs(5));
    assert_eq!(active_focus_action(&a, false, false, now), None);
    assert_eq!(
        active_focus_action(&a, false, false, now + Duration::from_secs(5)),
        Some(ActiveFocusAction::Restore)
    );
}

#[test]
fn effective_process_interval_is_event_only_when_hook_active() {
    let mut cfg = Config {
        poll_ms: 1000,
        ..Default::default()
    };

    // Without foreground hook, rule detection still polls.
    assert_eq!(
        effective_process_interval_inner(&cfg, true, false, false, false, false, false, false),
        Some(Duration::from_millis(1000))
    );
    // With foreground hook and no title rule, idle sleeps indefinitely.
    assert_eq!(
        effective_process_interval_inner(&cfg, true, false, false, false, false, false, true),
        None
    );
    // Active game with exit watcher and no pending window rule sleeps indefinitely.
    assert_eq!(
        effective_process_interval_inner(&cfg, true, true, false, false, false, true, true),
        None
    );
    // Auto-isolated game with exit watcher sleeps even when rules exist if hook is active.
    assert_eq!(
        effective_process_interval_inner(&cfg, true, false, true, false, true, false, true),
        None
    );
    // Without foreground hook, auto-isolated game still polls when rules exist.
    assert_eq!(
        effective_process_interval_inner(&cfg, true, false, true, false, true, false, false),
        Some(Duration::from_millis(1000))
    );
    // Blank window_title does not disable event-only idle.
    cfg.rules.push(Rule {
        exe: "sim.exe".into(),
        window_title: Some("   ".into()),
        enabled: true,
        ..Default::default()
    });
    assert_eq!(
        effective_process_interval_inner(&cfg, true, false, false, false, false, false, true),
        None
    );
    // Non-empty window_title rule keeps process polling active.
    cfg.rules[0].window_title = Some("Session".into());
    assert_eq!(
        effective_process_interval_inner(&cfg, true, false, false, false, false, false, true),
        Some(Duration::from_millis(1000))
    );
}

#[test]
fn focus_poll_interval_only_polls_when_needed() {
    let mut cfg = Config {
        watcher_enabled: true,
        fullscreen: FullscreenCfg {
            enabled: true,
            only_selected: false,
            ..Default::default()
        },
        ..Default::default()
    };

    // Hook inactive -> fallback poll.
    assert_eq!(
        focus_poll_interval_inner(&cfg, None, false, false, false, false),
        Some(FOCUS_POLL_INTERVAL)
    );
    // Hook active + location hook healthy (or non-game focused) -> zero polling.
    assert_eq!(
        focus_poll_interval_inner(&cfg, None, false, false, true, false),
        None
    );
    // Hook active + location fallback or title watch needed -> light poll.
    assert_eq!(
        focus_poll_interval_inner(&cfg, None, false, false, true, true),
        Some(FOCUS_POLL_INTERVAL)
    );
    // only_selected with no enabled rules/include never polls even if hook is unavailable.
    cfg.fullscreen.only_selected = true;
    assert_eq!(
        focus_poll_interval_inner(&cfg, None, false, false, false, true),
        None
    );
}

#[test]
fn has_enabled_fullscreen_target_respects_only_selected() {
    let mut fs = FullscreenCfg {
        enabled: true,
        only_selected: false,
        ..Default::default()
    };
    assert!(has_enabled_fullscreen_target(&fs));

    fs.only_selected = true;
    assert!(!has_enabled_fullscreen_target(&fs));

    fs.rules.push(config::FullscreenRule {
        exe: "   ".into(),
        enabled: true,
        ..Default::default()
    });
    fs.rules.push(config::FullscreenRule {
        exe: "cs2.exe".into(),
        enabled: false,
        ..Default::default()
    });
    assert!(!has_enabled_fullscreen_target(&fs));

    fs.rules[1].enabled = true;
    assert!(has_enabled_fullscreen_target(&fs));

    fs.rules.clear();
    fs.include.push("   ".into());
    assert!(!has_enabled_fullscreen_target(&fs));

    fs.include.push("cs2.exe".into());
    assert!(has_enabled_fullscreen_target(&fs));

    fs.enabled = false;
    assert!(!has_enabled_fullscreen_target(&fs));
}

#[test]
fn classify_fullscreen_target_filters_correctly() {
    let mut fs = FullscreenCfg {
        enabled: true,
        only_selected: true,
        ..Default::default()
    };
    fs.rules.push(config::FullscreenRule {
        exe: "player.exe".into(),
        window_title: Some("Game Mode".into()),
        enabled: true,
        ..Default::default()
    });
    assert_eq!(
        classify_fullscreen_target(&fs, 1, "player.exe"),
        FullscreenTarget::TitleRule
    );
    assert_eq!(
        classify_fullscreen_target(&fs, 1, "PLAYER.EXE"),
        FullscreenTarget::TitleRule
    );
    assert_eq!(
        classify_fullscreen_target(&fs, 1, "chrome.exe"),
        FullscreenTarget::Ignored
    );

    fs.exclude.push("player.exe".into());
    assert_eq!(
        classify_fullscreen_target(&fs, 1, "player.exe"),
        FullscreenTarget::Ignored
    );

    fs.exclude.clear();
    fs.rules[0].window_title = Some("   ".into());
    assert_eq!(
        classify_fullscreen_target(&fs, 1, "player.exe"),
        FullscreenTarget::Allowed
    );
}

#[test]
fn restore_retry_backoff_and_exhaustion() {
    let now = Instant::now();
    let mut failures = 0u8;
    assert_eq!(
        next_restore_retry(&mut failures, now),
        Some(now + Duration::from_secs(5))
    );
    assert_eq!(
        next_restore_retry(&mut failures, now),
        Some(now + Duration::from_secs(15))
    );
    assert_eq!(
        next_restore_retry(&mut failures, now),
        Some(now + Duration::from_secs(60))
    );
    assert_eq!(next_restore_retry(&mut failures, now), None);

    assert!(restore_succeeded(RestoreResult::Restored));
    assert!(restore_succeeded(RestoreResult::NoSavedLayout {
        scaling_complete: true
    }));
    assert!(!restore_succeeded(RestoreResult::NoSavedLayout {
        scaling_complete: false
    }));
    assert!(!restore_succeeded(RestoreResult::Incomplete));
    assert!(!restore_succeeded(RestoreResult::Failed));

    let mut a = Active {
        exe: "cs2.exe".into(),
        exe_utf16_lower: encode_lower_utf16("cs2.exe"),
        exe_utf16_is_ascii: true,
        pid: 100,
        proc_handle: None,
        rule: Rule {
            restore_on_alt_tab: true,
            ..Default::default()
        },
        since: now,
        applies: 0,
        last_window_attempt: None,
        entered: true,
        manually_reverted: false,
        window_rule_failed: false,
        seen_focus: true,
        focus_state: false,
        focus_since: now,
        launch_grace_until: None,
        restore_failures: 1,
        restore_retry_at: Some(now + Duration::from_secs(5)),
    };
    assert_eq!(active_focus_action(&a, false, true, now), None);
    assert_eq!(
        active_focus_action(&a, false, false, now + Duration::from_secs(5)),
        Some(ActiveFocusAction::Restore)
    );
    a.restore_failures = 3;
    a.restore_retry_at = None;
    assert_eq!(active_focus_action(&a, false, true, now), None);
}
