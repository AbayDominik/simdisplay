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
        pid: 100,
        proc_handle: None,
        exit_watcher: None,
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
