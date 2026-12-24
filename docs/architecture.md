# Architecture and decisions

## Crates

| Crate | Job |
| --- | --- |
| `contracts` | Events and types shared by providers and the app |
| `process` | Child processes with line-based JSON, killed with their parent |
| `agents` | Codex app-server and Claude Code adapters |
| `studio` | Client for Roblox's Studio MCP server, pinned to one place |
| `design` | Screen specification, styles, kits, layout solver, checks, compiler, undo |
| `render` | Draws a laid-out screen the way Roblox does |
| `assets` | Asset library, image tools, model loader and renderer |
| `project` | Project folders, ownership, skills, Luau index, SQLite history |
| `cloud` | Roblox Open Cloud: key check, asset upload, key storage |
| `bridge` | The MCP server that gives agents RoVora's own tools |
| `app` | The window and the command line |

## Decisions

**One Rust process, no web view.** The interface uses `gpui-kit` 1.1.0. This keeps one language and one set of types, at the cost of a younger interface library than a browser.

**Agents propose, RoVora applies.** An agent submits a screen specification. RoVora validates it and stores a draft. Only the app can write a screen to Studio, after the approval sheet or, if the person turned that on, by itself once the agent's turn has ended. No provider needs Studio write access.

**A specification, not generated Luau.** The compiler turns a specification into creates and property changes with stable node IDs. The same input always gives the same operations, a second preview of an applied screen is empty, and undo can restore exactly the properties RoVora changed.

**One pinned place.** Every write checks that the chosen Studio window and place are still the same. If a write's result is unknown, RoVora reads the place again and never repeats the write blindly.

**Manual edits win.** RoVora records the value it last wrote. A property that no longer has that value was edited by a person, so it is shown as a conflict and kept during undo.

**One owner for source.** If the project has a Rojo project file, the folder owns the scripts and RoVora does not write scripts in Studio. Otherwise Studio owns them. Script Sync is not detected.

**Evidence is labelled.** A static check, a Studio layout measurement and a playtest interaction are different kinds of result and are never merged.

## Limits found while building

- Studio's change-history recording does nothing when code runs through the MCP server, so Ctrl+Z in Studio does not undo an applied screen. Use RoVora's own undo.
- Text is measured with the fonts from the installed Studio. The largest layout difference measured in the latest runs was 5 px. Without Studio installed, a spare font is used and text sizes are estimates.
- Studio cuts a tool result at 100,000 characters. Longer replies are read in pieces.
- Bevel and miter outlines on rounded boxes have square corners in Studio. The preview draws them that way and a check reports them.
- `DeviceSafeInsets` covers the area under Roblox's top bar. Only `CoreUISafeInsets` leaves it free.

## Previews

`render` takes the solved layout and draws gradients, outlines, tiles, slices, tint, rotation and text. `submit_screen` returns these drawings to the agent, so it can look at its work and correct it. They are drawings, not Studio captures, and are labelled that way.

Motion (spin, float, wiggle, drift, pulse, turn, shine) is part of the specification. The installed controller runs it and stops it when the player has reduced motion turned on.

`rovora-studio render --project <folder> --screen <id> --out <folder>` writes the drawings to files. `verify --studio <window name>` picks one of several open Studio windows.

## Uploads and inserts

`make_model` works the same way: it writes the script to that folder, the app shows it, and only the app starts Blender. `blender.py` runs the script or a skill's own Blender program, joins the meshes, bakes all colours into one texture, scales the result and exports a GLB. It also records every vertex of every animation frame. The viewer plays that recording, so rigs, moving objects and shape keys need no separate code.

Roblox plays bones, not recorded vertices. So `blender.py` finds the bones from the same recording: it fits one turn and one move per frame to each part or original bone, and parts that move as one share a bone. A part that stretches gets four bones at the corners of a pyramid around it, which only move; blending them gives any stretch exactly. The result is compared with the recording, and the agent is told when it differs. `rig.rs` writes one `KeyframeSequence` for each clip. The clips are uploaded with the model, and inserting it adds `Animation` objects and a short script that plays the clip named in the model's `Animation` attribute.

Drawing runs on worker threads and never blocks the window.

An agent cannot upload anything. Its `request_upload` and `request_insert` tools write a request to `.rovora/requests` in the project and wait up to 10 minutes. The app shows the request as a card. Only a click on that card starts the upload or insert, and the result goes back to the agent through the same folder.

The key never leaves the app process. The bridge, which the agent talks to, has no code that reads it.

An upload is sent once. If the connection breaks after sending, RoVora reports an unclear result instead of sending the file again, because a second upload would make a second asset. A model that contains scripts is not inserted.

Generated pictures arrive as an event from Codex. The app copies the file into the asset library, and screens refer to it as `asset:<id>`. Previews draw the local file. The compiled screen uses the Roblox ID, so a picture stays blank in Studio until it is uploaded; the app warns about this during review.
