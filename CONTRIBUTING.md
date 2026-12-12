# Contributing to Sim Display

Thank you for your interest in contributing to Sim Display!

Contributions of all kinds are welcome, whether you're fixing a bug, improving an existing feature, suggesting an idea, updating documentation or working on the application itself.

This guide explains how to report problems, discuss changes, set up a development environment and submit contributions.

If you're new to the project, start with the [README](README.md) to understand what Sim Display does and how its components work.

## Before you start

### Found a bug?

Before opening a new issue, search the [existing issues](https://github.com/AbayDominik/simdisplay/issues) to see whether the problem has already been reported.

If it hasn't, use the [Bug report](https://github.com/AbayDominik/simdisplay/issues/new?template=bug_report.yml) form.

A useful bug report should include:

- The Sim Display version and Windows version.
- A description of what happened and what you expected.
- Steps to reproduce the problem.
- Relevant hardware and monitor information, when applicable.
- Relevant application logs or error messages.

The more accurately a problem can be reproduced, the easier it is to investigate.

### Have an idea for a feature?

Use the [Feature request](https://github.com/AbayDominik/simdisplay/issues/new?template=feature_request.yml) form.

Describe the problem you're trying to solve, why the current behavior is insufficient and how you would like the application to improve.

For larger features or changes to existing behavior, open an issue and discuss the proposed approach before starting implementation. This helps establish whether the idea fits the project and avoids spending time on changes that may need a different design.

Small, straightforward fixes generally don't need extensive discussion beforehand.

### Security vulnerabilities

Please do not report security vulnerabilities through public issues or pull requests.

Follow the instructions in [SECURITY.md](SECURITY.md) and use GitHub's private vulnerability reporting feature.

## Ways to contribute

There are several ways to help improve Sim Display:

- **Bug fixes:** Fix crashes, incorrect display configurations, detection problems and other unexpected behavior.
- **Features:** Improve display management, game automation, window sizing and other functionality.
- **Performance:** Reduce unnecessary background work and improve responsiveness.
- **User interface:** Improve usability, accessibility and consistency.
- **Localization:** Improve existing English and Hungarian translations.
- **Documentation:** Correct mistakes, improve explanations and add missing information.
- **Testing:** Reproduce reported problems, test changes on different Windows configurations and provide useful feedback.

You don't need to contribute code to help the project. Reproducible bug reports and detailed feedback are valuable too.

## Development environment

Sim Display is written in Rust and targets 64-bit Windows.

### Requirements

To build the application, you'll need:

- Windows (recommended for developing and testing Windows-specific functionality).
- [Git](https://git-scm.com/downloads).
- [Rust and Cargo](https://www.rust-lang.org/tools/install) using the stable toolchain.
- The Rust `rustfmt` and `clippy` components.

Install the stable toolchain and required components:

```bash
rustup toolchain install stable
rustup component add rustfmt clippy
```

Linux-based development environments, including GitHub Codespaces, can be useful for editing and running applicable checks. However, actual Windows display behavior must be validated on Windows.

### Fork and clone the repository

The recommended workflow is to work in your own fork rather than directly on the project's `main` branch.

1. Fork [AbayDominik/simdisplay](https://github.com/AbayDominik/simdisplay).
2. Clone your fork:

```bash
git clone https://github.com/YOUR-USERNAME/simdisplay.git
cd simdisplay
```

3. Add the original repository as an upstream remote:

```bash
git remote add upstream https://github.com/AbayDominik/simdisplay.git
```

4. Create a branch for your changes:

```bash
git switch -c fix/short-description
```

Use a descriptive branch name that reflects the work being done. For example:

```text
fix/display-restore
feat/custom-window-sizing
docs/update-installation-guide
```

Keep each branch focused on one logical change.

## Building the application

From the repository root, build the release version with:

```bash
cargo build --release --locked
```

The `--locked` flag ensures Cargo uses the committed dependency lockfile without silently updating dependency versions.

The compiled output is placed in:

```text
target/release/
```

The project also includes Windows packaging scripts and an Inno Setup installer definition. See `scripts/` and `setup.iss` when working on packaging or installation.

## Code quality and testing

Before submitting a pull request, run the checks relevant to your changes.

These are the same primary checks used by the project's GitHub Actions build workflow.

### Formatting

Check Rust formatting:

```bash
cargo fmt --all -- --check
```

To apply formatting automatically:

```bash
cargo fmt --all
```

### Tests

Run the test suite:

```bash
cargo test --locked
```

When adding functionality or fixing a bug, add or update tests where practical.

For example, changes involving configuration should consider serialization, default values and compatibility with existing configuration files.

### Clippy

Run Clippy with warnings treated as errors:

```bash
cargo clippy --all-targets --locked -- -D warnings
```

### Release build

Verify that the application builds successfully:

```bash
cargo build --release --locked
```

### Before submitting

Ideally, all four checks should pass before opening a pull request.

The repository's GitHub Actions workflow also performs these checks on Windows. It builds and packages the Windows downloads, so contributors should review the workflow results after submitting their changes.

If a check cannot be run in your environment, explain that in the pull request rather than claiming it passed.

## Development guidelines

Sim Display interacts with Windows display configuration, running processes, game windows and the system tray. Changes in these areas can affect the entire desktop, so reliability and compatibility are important.

### Display configuration

When modifying display-related functionality:

- Do not assume every monitor supports the same resolution or refresh rate.
- Consider different monitor arrangements, resolutions, refresh rates and DPI scaling.
- Avoid relying on a particular monitor order or configuration.
- Handle unsupported display modes and Windows API failures appropriately.
- Preserve the ability to restore the previous display configuration.
- Consider what happens when applying a profile fails partway through.

For display-related changes, testing on actual Windows hardware is strongly preferred.

Save a recoverable desktop configuration before manually testing changes that alter monitor layouts.

### Configuration compatibility

Sim Display stores user settings and saved profiles in:

```text
%APPDATA%\sim-display\
```

Existing users may have configuration files created by older releases.

When changing configuration structures or adding settings:

- Preserve compatibility with existing configurations wherever possible.
- Provide sensible defaults for newly introduced settings.
- Use appropriate deserialization defaults or explicit migrations when needed.
- Add tests for configuration loading and serialization.
- Avoid discarding or overwriting existing user data unexpectedly.

Changes to the recovery process deserve particular care.

### Game detection and automation

When modifying process detection, fullscreen automation or display restoration, consider:

- Games that use launchers or multiple processes.
- UWP/Xbox applications.
- Games that create their windows after a delay.
- Fullscreen applications and focus changes.
- Alt-Tab behavior.
- Game exits, failed launches and unexpected process termination.

Changes to polling or monitoring should also preserve the application's idle behavior. Avoid introducing unnecessary continuous process scans or focus checks.

### Window sizing

Window-sizing changes should account for different desktop arrangements and monitor coordinate spaces.

When applicable, test:

- Windows spanning multiple displays.
- Custom window positions and dimensions.
- Captured coordinates from running applications.
- Borderless window behavior.
- Different DPI scaling configurations.

### Localization

Sim Display supports English and Hungarian.

User-facing text should use the existing localization system rather than introducing hardcoded strings directly into the interface.

When adding or changing text:

- Provide the appropriate English and Hungarian translations.
- Keep the meaning consistent between languages.
- Check that longer translated labels fit the interface.
- Preserve dynamic values and timestamps in activity messages.

### Performance

Avoid introducing unnecessary background work.

In particular, changes to the engine, GUI or system tray should consider:

- CPU usage while the application is idle.
- Unnecessary process and focus polling.
- Responsiveness when settings change.
- Background behavior when the main window is hidden.

Performance improvements should be based on reproducible measurements where possible.

### Dependencies

Avoid introducing additional dependencies unless they provide a clear benefit.

When changing dependencies:

- Explain why the dependency is needed.
- Prefer well-maintained crates with appropriate licenses.
- Update `Cargo.toml` and `Cargo.lock` together.
- Consider the impact on Windows builds and existing functionality.

Do not commit compiled binaries, temporary build output or personal configuration files.

## Pull request process

Once your changes are ready:

1. Make sure your branch contains the intended changes.
2. Run the relevant formatting, test, lint and build checks.
3. Review your own diff and remove unrelated modifications.
4. Push your branch to your fork.
5. Open a pull request targeting the `main` branch of this repository.

The repository includes a [pull request template](.github/PULL_REQUEST_TEMPLATE.md) to help structure your submission.

### What to include in a pull request

A good pull request should explain:

- **What changed:** A clear summary of the implementation.
- **Why it changed:** The problem being addressed or the improvement being made.
- **How it was tested:** Commands, test results and manual testing details.
- **Compatibility:** Any effects on existing profiles, settings, game rules or users.
- **Visual changes:** Screenshots or recordings when modifying the interface.

Link any related issues. If the pull request fully resolves an issue, use GitHub's `Closes #123` syntax in its description.

Keep pull requests focused and avoid combining unrelated changes.

### Review process

Pull requests are reviewed before being merged.

You may be asked to clarify implementation details, make changes, add tests or address compatibility concerns.

Not every proposal will necessarily be accepted. Decisions depend on the project's direction, technical feasibility, compatibility, maintainability and the needs of its users.

Please allow reasonable time for review. There is no guaranteed review or merge timeframe.

## License and contributions

Sim Display is distributed under the **GNU General Public License v3.0 only (GPL-3.0-only)**.

By submitting a contribution, you confirm that you have the right to submit the work and that you understand it will be distributed as part of the project under its existing license.

Only submit code, documentation and assets that you created or have permission to contribute.

If your contribution includes third-party code, artwork, fonts or other assets, identify their original source and applicable license. Do not copy material into the repository without checking its licensing requirements.

See the [LICENSE](LICENSE) file for the full license text.

## Thank you

Every contribution helps make Sim Display better.

Whether you're fixing a problem, improving documentation, testing a new configuration or adding functionality, your time and effort are appreciated.

Thank you for helping improve Sim Display.