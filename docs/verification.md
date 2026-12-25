# Verification record

Recorded on 24 December 2026, Windows 11 build 26300, Rust 1.100.1, in an unpublished place made for the test.

## Settings menu, end to end

`rovora-studio verify` ran twice: once with the built-in settings kit and once with a menu designed by Codex. In both runs:

- the approved changes were applied and read back (43 and 28 operations)
- a second preview had no operations
- six device presets were measured in Studio with no findings
- a playtest clicked open, all three controls and close, and each did what it should
- an edit made by hand in Studio survived both a new preview and undo

![The menu open in a Studio playtest](images/studio-playtest.jpg)

## The app

Driven through its real window: every page, canvas drag and undo, the reasoning slider, a Codex turn that produced a new screen, review and apply to Studio, a playtest, and undo.

![Design Studio](images/design.jpg)

## Not verified

- A real Claude turn, because Claude Code was not signed in. The Sign in button was checked with a stand-in program
- Dictation, the file pickers and asset import through the window
- macOS
- Gamepad navigation and loading performance
- Published or team-edited places

## Images and uploads

Checked in the app window with Codex (`gpt-6.1-sol`, low):

- One message produced a generated icon in the chat, a screen draft that uses it, and an upload request. The picture is still there after a restart.
- A wrong key shows an error and is not stored. A good key is stored and the waiting upload continues.
- Upload, polling and the returned ID, using a local server that stands in for Roblox.
- Insert into a disposable place, read back from Workspace. A model with scripts was refused.

![A generated icon in the chat](images/image-generation.jpg)

Not checked: an upload to Roblox itself, and an upload to a group. Both need a real API key.

## Previews compared with Studio

Two shops with 201 and 136 objects were installed in a disposable place with `verify`, measured for eight devices in two states each, and captured in play.

- The largest layout difference was 5 px for the first shop and 0 px for the second.
- Captures and previews matched by eye in fonts, outlines, tiled studs, gradients and position. Pictures that are not on Roblox yet are blank in Studio.
- The second shop was made by Codex (`gpt-6.2-sol`, medium) from one sentence. It received previews of its draft and revised it.

## 3D models from Blender

Claude Sonnet 5.6 (medium) with a stud voxel skill, Blender 5.3, on 24 December 2026.

- One prompt gave a frog in Blender. The model looked at its own pictures, corrected the frog once and asked for the upload. It was uploaded to Roblox for real, passed moderation and was inserted in an open place, all in 1 minute 57 seconds.
- A second prompt asked for a jumping frog. Both of its clips play in the chat and in Assets.
- Frame rate of the live view, measured in the unoptimised test build: 85 to 95 fps in the chat, 110 to 119 fps in Assets. A model with 19,992 triangles takes about 10 ms a frame to draw.
- A test turns a moving model through 40 angles in a wide and a tall frame and checks that nothing touches an edge.
- **Auto accept everything**: a command that needs permission, a Blender script, an upload to the stand-in server and an insert in Studio all ran without a click.

Uploads and inserts, against Roblox itself and an open place in Studio, on the same day:

- A frog with two clips and a mushroom that squashes were uploaded with their animations. Roblox kept the bones, and its importer kept size and axes. In play mode both moved like the preview; the frog's body rose from 1.6 to 5.6 studs.
- An MP3, a PNG and a `.rbxmx` model were uploaded and inserted as a Sound, a Decal and a Model.
- Roblox refused an MP4, because the account has no verified ID. Inserting a VideoFrame was checked without a video of our own.
- One prompt to Claude Sonnet 5.6 with **Auto accept everything** on: a duck with Walk and Idle was made, uploaded with both animations and inserted in about 70 seconds without a click. It walks in play mode.

## Compacting

Real chats on 24 December 2026, with Claude Sonnet 5.6 (medium) and Codex `gpt-6.1-sol` (low).

- `/compact` with words to keep, Claude: 25k tokens became a 3.4k summary. The next answer still had both names and the number. With the fixed instructions, that answer used 23.9k tokens, so a short chat gains little.
- `/compact`, Codex: the next answer still had the number. Stopping halfway left the chat usable.
- Auto-compact, Claude: it ran between a message and its answer, in a chat reopened after a restart. The threshold was lowered with a Claude Code environment variable to reach it quickly.
- Auto-compact, Codex: seen with a very low limit in a direct test of Codex, not in the app.

## Windows 10

Checked on 25 December 2026 on GitHub's Windows Server 2022 machine, build 20348. It has the Windows 10 desktop and none of what Windows 11 added. GitHub does not offer Windows 10 itself.

- All unit tests, and the installer: install, run, remove.
- The real window: every page, the four glass strengths, a design on eight devices, a code file, a 3D model, the command palette, the sidebar animation and the smallest window size, compared by eye with Windows 11.
- With transparency effects switched off in Windows, the window is solid and Settings says why.
- That Windows' own `tar` cannot read xz data. RoVora opens those files itself.

Not checked there: a Windows 10 PC, a real graphics card, how the window feels while it is moved, agents, Roblox Studio, Blender, and pictures from PDF and video files.
