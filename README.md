<img src="src-tauri/icons/128x128.png" width="72" alt="">

# Pippa: update all your Windows apps in one place

**Politely Installs Program Patches, After asking.**

[**Download Pippa for Windows**](https://github.com/mcpanayides/Pippa/releases/latest) · free, open source, no adverts

Pippa is a small app updater for Windows 10 and 11. She shows you which of your installed programs have updates, and installs the ones you tick. She is a friendly window for `winget upgrade`, so you never need to open a terminal.

![Pippa's window: a list of Windows apps with updates, each with a tick box, and a button to install them](docs/pippa.png)

## Get Pippa

Go to the [latest release](https://github.com/mcpanayides/Pippa/releases/latest) and download one of these:

- **Pippa_…_x64-setup.exe** installs Pippa for you alone, without needing an administrator. She can then update herself.
- **Pippa_…_portable.exe** runs without installing. She tells you about newer versions, and you download them yourself.

You need Windows 11, or Windows 10 version 1809 or later, on a 64-bit PC.

**Windows may say it doesn't recognise Pippa.** That is because she doesn't have a paid code-signing certificate yet. If you downloaded her from the page above, choose *More info*, then *Run anyway*. You can also [check the download](#check-your-download) first.

## What she does

- Asks first. Nothing is installed until you press the button, and only what you ticked.
- Updates one app at a time, and tells you how each one went.
- Leaves apps that need extra care unticked, such as databases, virtual machines and Linux on Windows, and says why.
- Remembers which apps you unticked.
- Cleans up after herself. Downloads go to a temporary folder and are deleted when each update ends, even if it fails.
- Updates on a schedule, if you set one.
- Finishes the app she is working on if you close her window halfway.

## Updates on a schedule

![Choosing weekdays at 20:00 and weekends at 03:00](docs/schedule.png)

Choose *Set a schedule* to let her update your apps by herself. She updates every app you haven't unticked, including ones that turn up later. Pick the days and the time, such as weekdays at 20:00, and add as many times as you like, such as weekends at 03:00. She can wake the PC for it, too.

Windows' own Task Scheduler opens her at those times, so she never runs in the background. She works from the taskbar and closes when she is done. Next time you open her, she tells you how it went. Without a schedule, she only looks for updates when you open her.

Some apps show a Windows permission prompt while they update. That prompt comes from the app's own installer. During a scheduled round, an app whose prompt nobody answers is skipped.

## Where the updates come from

Pippa uses [winget](https://learn.microsoft.com/windows/package-manager/winget/), Microsoft's package manager, which is part of Windows. She can update any app winget knows, including many you installed yourself. If winget is missing, Pippa helps you get it from the Microsoft Store.

She doesn't update Windows itself or your drivers.

## Privacy

Pippa has no accounts, no adverts and no tracking. She contacts GitHub to see whether there is a newer Pippa. winget contacts its own sources and the makers of the apps you update.

Your ticks and a history of what was installed stay on your PC. Choose *History* in the window to see them.

## Check your download

Every release is built by GitHub from the code on this page, and GitHub keeps a signed record of it. With the [GitHub CLI](https://cli.github.com) you can check that a file is the real one:

```
gh attestation verify Pippa_1.0.0_x64-setup.exe --repo mcpanayides/Pippa
```

When Pippa updates herself, she refuses any file that isn't signed with her own key.

## Questions

**How do I update all my apps on Windows at once?** Open Pippa, leave the apps ticked, and press *Install updates*.

**How is this different from `winget upgrade --all`?** You see what will change first, you choose, and you get a plain answer for each app. Downloads are also cleaned up afterwards.

**Can Windows update my apps automatically at night?** Yes. Set a schedule in Pippa.

**Is Pippa free?** Yes, for everyone, and the code is on this page.

**An app keeps coming back in the list. Why?** Some apps don't tell Windows which version they are, so winget can't see that they are up to date. Untick them, and Pippa will remember.

**Something went wrong.** [Open an issue](https://github.com/mcpanayides/Pippa/issues) and say what Pippa told you.

If Pippa saves you time, a star helps other people find her.

## Build her yourself

You need [Rust](https://rustup.rs), [Node.js](https://nodejs.org) and the [Tauri prerequisites](https://tauri.app/start/prerequisites/).

```
npm install
npm test
npm run dev
```

To try the window without touching your own apps, set `PIPPA_WINGET` to a script that answers like winget. The tests in `src-tauri/src/main.rs` contain one.

To publish a version, change it in `package.json`, `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`, describe it in `CHANGELOG.md`, and push a tag such as `v1.0.1`.

## Licence

[MIT](LICENSE). Made by Mia Christina Panayides.
