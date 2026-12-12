
<!--
Thank you for contributing to Sim Display!

Please keep pull requests focused on a single change.
For larger changes or new features, consider opening an issue
first to discuss the proposed approach.
-->

## Description

<!--
Provide a clear summary of what this PR changes.
Explain the problem being solved and the approach taken.
-->

## Motivation and context

<!--
Why is this change needed?
Describe the problem, use case, or improvement behind it.
-->

## Related issue

<!--
Link any related issues. Use "Closes #123" if this PR
fully resolves an existing issue.
-->

Closes #

## Changes made

<!--
List the main changes. Include important implementation details
that reviewers should know about.
-->

-

## Validation

<!--
Explain how the changes were tested.
Include commands, test results and manual testing details.
If something could not be tested, explain why.
-->

**Automated checks**

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo test --locked`
- [ ] `cargo check --target x86_64-pc-windows-gnu --all-targets` (when applicable)

**Manual testing**

<!--
Describe any manual tests performed, including Windows version,
hardware configuration, games or monitor setups where relevant.
-->

## Screenshots and recordings

<!--
For changes affecting the GUI, display layouts, system tray or
window sizing, include before/after screenshots or a recording.

Remove this section if there are no visual changes.
-->

## Compatibility and user impact

<!--
Describe any changes that could affect existing users.

Pay particular attention to:
- Existing configuration files and saved display profiles.
- Display detection, resolution and refresh-rate handling.
- Game rules and fullscreen automation.
- Window sizing and display restoration.
- Installation, uninstallation and automatic updates.

Mention any breaking changes or required migration steps.
Write "No known compatibility impact" if appropriate.
-->

## Documentation and localization

<!--
Mention any relevant documentation or localization changes.
-->

- [ ] README or other documentation updated where necessary.
- [ ] User-facing strings use the localization system.
- [ ] Hungarian translations updated where applicable.
- [ ] No documentation or localization changes were necessary.

## Contributor checklist

- [ ] I have reviewed my changes before submitting.
- [ ] I have added or updated tests where appropriate.
- [ ] Existing functionality has not been unintentionally broken.
- [ ] I have not included secrets, credentials or sensitive personal information.

## Additional notes

<!--
Anything else reviewers should know?
Include design decisions, limitations, trade-offs or follow-up work.
-->
