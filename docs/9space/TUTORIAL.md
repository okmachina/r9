# A day using 9space

This illustrated walkthrough is the proposed end-state, not an installation guide for an existing desktop. Commands, panes, screenshots and outputs are illustrative. Open [the original full-screen HTML walkthrough](wireframes/tour.html) or [interactive layout concept](wireframes/workspace.html) locally. The PNGs below are independently rendered concept plates of the same screens, checked into the repository for durable GitHub-readable documentation.

## 1. Open a project — spatial desktop

![9space spatial desktop with mounted volumes and project folder context menu](wireframes/01-spatial.png)

Boot r9, open the project folder from the spatial desktop, then button 3 / context menu → **New workspace**. Desktop volumes include a local root, home, and (if authorized) remote build resources. The workspace is initialized with a private project namespace, not shared global identity.

## 2. Develop in tiles

![Acme editor, tree, diagnostic pane and rc terminal arranged into tiled workspace](wireframes/02-tile.png)

Open Acme and rc, optionally a file-browser pane and +Errors. Use ordinary Acme tags and mouse chording. Plumb a compiler diagnostic into Acme to jump to the source. Terminal and app state are independent of layout.

## 3. Launch Ladybird from rc

![Ladybird takes over the rc pane next to Acme while the original terminal stays alive](wireframes/03-browser.png)

From rc, launch Ladybird with a local development URL. It occupies the same pane as a graphical surface; rc remains alive. Swap to the terminal through the pane tag or keyboard shortcut. This is a proposed native surface integration, not a claim that current r9 supports interactive general browsing. The sample browser shows a clipped CSS action label.

## 4. Connect the workspace

![Canvas showing typed Acme-to-tests-to-Ladybird and screenshot-to-agent-to-review connections](wireframes/04-canvas.png)

Switch from Tile to Canvas. Drag from an output port to a compatible input port. Connect Acme's saved-file path event to a named test action, and successful tests to browser reload. Connect capture's image output to an authorised agent and its proposed patch output to review. Connections have typed semantics, rights, quotas, state and event streams; not raw shell execution. Return to Tile without losing a process or link.

## 5. Capture a bug and review the fix

![Scoped agent prompt and before-after patch review showing proposed CSS fix](wireframes/05-review.png)

Capture the specific Ladybird window, supply the image and request scoped access to the fixture stylesheet. The agent proposes a patch rather than applying it automatically. Review the before/after visual and diff, then Apply patch or Reject. The user is the approving principal; an agent cannot acquire unrelated windows, clipboard or files. This is a conceptual fixture, not a claim that an agent actually ran against native r9.

## 6. Reconnect remotely

![Session selector with remote Ladybird and rc panes alongside local Acme](wireframes/06-remote.png)

Detach from the workspace while live processes continue. From another authorised r9 machine, attach to the workspace or import a single pane. View the remote QEMU/build terminal and browser alongside local Acme. Reconnect does not recreate processes; after a reboot, restoring layout starts new processes only by explicit consent. All cross-process local and remote app resources travel by JetStream 9P and delegated access.

## Input and layout

| Gesture | Proposed meaning |
|---|---|
| Left button | Select, navigate, manipulate |
| Middle button | Execute selected text/contextual commands |
| Right button | Plumb text or context menu |
| Drag tag | Move window or change tile position |
| Drag port | Wire matching component events/states |
| Super+Space | Switch layout (Tile, Canvas, Spatial, Focus) |
| Super+Enter | Create rc pane |
| Super+P | Swap app/terminal surface within pane |

Shortcuts, colors and chrome remain design proposals. All native milestones must validate real guest input, renderer, 9P service boundaries and screenshots, as tracked in [PLAN.md](PLAN.md).

### Wireframe reproduction

`wireframes/render.py` draws the six PNG plates with Pillow and DejaVu Sans Mono. The standalone HTML files preserve the earlier visual walkthrough and interactive layout concepts with no remote assets. Both variants are mockups, never exact-head guest evidence.
