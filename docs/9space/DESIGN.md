# RFD: 9space, the native r9 graphical workspace

Status: proposed; interfaces below are sketches, not implemented contracts. Parent issue: [#80](https://github.com/okmachina/r9/issues/80).

## Intent

Make the desktop a programmable, distributed workspace rather than a conventional desktop plus a terminal multiplexer. Users should be able to work in Acme, rc, Ladybird and GUI tools; switch layout without killing anything; route typed events between panes; and mount a remote pane or live workspace with explicit authority. Agents are ordinary clients of the same file services, not privileged desktop automation processes.

### Influences

| Project | Adopt | Do not import wholesale |
|---|---|---|
| [Plan 9 Rio](https://9p.io/sys/doc/rio/rio.html) | Window files, window-local devices, terminal semantics, recursive Rio, mouse interaction | A second competing window server |
| [Acme](https://9p.io/sys/doc/acme/acme.html) | Executable editable tags, mouse chording, columns, text selection, plumber, control files | A browser/editor rewrite, or pretending all graphical apps are text |
| [Ratspace](https://ratspace.io/) ([components](https://ratspace.io/docs/components.html), [protocol](https://ratspace.io/docs/protocol.html), [sessions](https://ratspace.io/docs/sessions.html)) | App/terminal panes, tiles, spatial canvas, typed component wiring, detachable sessions, remote panes | Smithay, Wayland, PTYs or Ratspace's independent IPC stack |
| [9/UX](https://progrium.github.io/9ux/) ([design](https://github.com/progrium/9ux/blob/main/docs/design.md)) | Spatial files, global application menus, native controls, accessible/inspectable UI tree, typed drag/drop, resource and association files | Apple resources or unnecessary Macintosh compatibility |
| Ladybird | Native browser view and proven Skia graphics substrate | Making the web compositor the desktop window manager |

## User model

A session owns a live workspace set. A workspace owns layout state, links, and window references, not necessarily process lifetime. A pane groups one or more surfaces: e.g. rc starts Ladybird, and the browser occupies that pane while rc remains alive. A window has a stable session-scoped identifier, independent namespace, input focus, geometry, label, and surface lifecycle. Closing a view is different from terminating a process or revoking authority. Classic Rio may run alone or recursively inside 9space.

Layout presentations are mutually switchable views of the same workspace: Tile (development), Canvas (free spatial layout with connections), Spatial (traditional 9/UX-like desktop and mounted volumes), Focus (one maximised pane), and optionally scrolling columns later. Retain per-mode geometry, focus history and pane IDs. A workspace can be exported as a manifest using portable resource names but not ambient capabilities. Persist layout/link definitions separately from live state: reconnect after detachment retains processes; restore after reboot starts new processes only by explicit policy.

Acme-style tags generalise to native windows: command text is editable, app actions are discoverable, and commands run only with the initiating principal's namespace and authority. Suggested shortcuts (not fixed): Super+Space cycles layouts; Super+Enter adds an rc pane; Super+P swaps pane surfaces. Preserve Plan 9 three-button semantics and supply keyboard/trackpad alternatives; don't assume button 3 is always available.

## Architecture

```mermaid
flowchart TD
  A[Acme / rc / legacy Rio apps] --> D[Native libdraw protocol]
  U[9UX-style libux apps] --> D
  B[Ladybird browser UI] --> S[Surface presentation adapter]
  R[Remote window view] --> S
  D --> W[Rio window service]
  S --> W
  I[Native keyboard / pointer] --> W
  W --> L[9space workspace layout]
  W --> C[Display composition / raster backend]
  C --> F[Native framebuffer]
  W <--> P[Plumber / typed links]
  W <--> Q[Session and authority services]
  G[Agent / native test client] --> Q
```

Edges crossing processes are **JetStream 9P**, not implicit sockets or a parallel RPC bus. See root [AGENTS.md](../../AGENTS.md) and [C2RUST.md](../../C2RUST.md). Private mounts are selected by the caller; examples use `/mnt/wsys`, not a global registry.

The existing graphics foundations are useful: Skia CPU raster/Canvas (#300, #310), display-list replay (#318), fontsrv (#340), and the restricted fetched-page witness with a separate compositor (#406). These do not prove native interactive windowing, device input or general web rendering. Preserve the Ladybird compositor boundary; a browser surface adapter presents completed generations to Rio, never hands browser memory or a process-local handle to the desktop. Coordinate interface changes with #88, #240, #245 and security prerequisite #299. Use genuine upstream Skia C++ behind a minimal Rust-owned adapter; match libmemdraw channel, clipping, alpha and draw protocol semantics before replacing any algorithm. Retain compatibility clients for Draw, mouse, console and snarf; no global `draw` state or unbounded frame buffers.

## Proposed file contracts

Keep existing Rio semantics from [rio(4)](https://9p.io/magic/man2html/4/rio) and Acme from [acme(4)](https://9p.io/magic/man2html/4/acme). The following is an additive namespace sketch, to be reviewed and specified before implementation:

```text
/mnt/wsys/
    ctl, event
    workspaces/clone
    workspaces/<id>/{ctl,layout,event,manifest,windows,links}
    windows/<id>/{ctl,label,tag,geometry,event,window}
    windows/<id>/ports/{in,out}/<name>/{type,data,event}
    windows/<id>/ui/...
/mnt/session/<id>/{ctl,state,event,views}
/mnt/ux/<app>/...           # optional scoped app UI/resource tree
```

`ctl` operations validate arguments and rights before admission. `event` streams need explicit version, sequence, cancellation and gap/overflow semantics. Layout updates are atomic and reject unknown IDs, conflicting generations and invalid geometry. Each opened resource has access checks, per-client fids, partial I/O semantics, bounded allocations, proper Tflush/clunk and teardown. The exact formats, Qid identity/version, file modes and authorization contract must be reviewed before coding. Compatibility files should not be silently repurposed; extension paths are negotiable.

Example *proposed*, not current commands:

```sh
echo tile > /mnt/wsys/workspaces/rio-port/layout
echo 'split right' > /mnt/wsys/windows/42/ctl
echo 'Put Look Plumb' > /mnt/wsys/windows/42/tag
```

### Surface transport

Start with a CPU-backed buffer with geometry, stride, pixel format, colour space and immutable completed frame generation. A bounded staged-frame write/commit operation is preferable to publishing incomplete data; damage regions are validated server side. Old generations stay readable only while an authorized lease is alive. Drop stale generations, backpressure on slow clients, and fail closed on invalid/unsupported pixels. Preserve classic Draw operations independently of this newer surface path. Remote delivery may send damage or encoded frames only after base correctness and measurements; no shared memory descriptors across the 9P service boundary.

### Typed connections and Plumber

Classic Plumber routes names and messages. Persistent graph edges are an additional small service, not a new transport and not a rewrite of Plumber. For each port publish name, direction, type, kind (event/state), size/rate limit and required authority. Explicit user-created edges connect matching types; distinguish lossless ordered events from coalescible latest-state. A connection needs read authority at its source and write authority at target, enforced by both endpoints. Cycle prevention/budgets, cancellation and stale events are mandatory. Prevent shell injection: a file path or text event is never automatically a shell command. Execute a build only through a named reviewed action. Examples:

```mermaid
flowchart LR
  A[Acme: file.saved] --> B[Tests: run]
  B -->|pass| C[Ladybird: reload]
  E[Capture: image/png] --> F[Agent: image]
  F -->|patch| G[Review: diff]
  H[File browser: selection] --> I[Acme: open]
```

### Native UI and agent interaction

Port 9/UX's useful file-level conventions: libux controls/dialogs, per-application UI trees (uitree), uxd aggregation with rights, typed clipboard/drag, spatial desktop associations and resources. Semantic UI control operations must exercise the same application logic as physical clicks and enforce the same permissions. Allow inspecting or activating an authorised button, field or menu without granting global input, screen capture, or browser document access. An agent screenshot request is for one explicitly delegated surface; edit requests are limited to a named resource tree; review/apply is a separate principal action. Avoid embedded permissions in manifests; require fresh delegation on import or restart. No blanket automation grant or global namespace.

### Remote sessions

With explicit authenticated delegation a viewer may mount one remote surface or a live session and present it next to local windows. Viewer, input, clipboard, capture and action rights are distinct. Disconnect/reconnect must not transfer ownership or create two uncontrolled input writers; attach state and revocation are visible. Remote server owns processes, dimensions and frames; local import owns its view and layout geometry. Start one authenticated guest-to-guest view before adding compression, multiple monitors or migration. No cross-machine process migration claimed.

## Visual identity

Plan 9 cream, sage, blue and dark ink; square edges, restrained executable tags, clear focus, few icons. Modern but not a copy of 9/UX or Ratspace. The original [Glenda-inspired pixel mascot](assets/glenda-9space.png) is a proposed 9space mark, with an indexed 64×64 variant for terminals. See asset provenance.

## Out of scope initially

Wayland/X11, hardware GPU acceleration, full browser compatibility claims, remote persistence after host loss, multi-monitor policy, arbitrary visual scripting, complex animation and a full desktop app suite. No self-approval or self-merge. This proposal introduces no runtime changes and has no running-guest screenshots.
