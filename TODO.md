# TODO

Planned native capability tracks kept out of the initial desktop release:

1. **Editor, IDE, and terminal context adapters**
   - Read active document paths (`AXDocument`), project roots, and selected text from editors and IDEs.
   - Query live working directories and scrollback via Ghostty, Kitty, WezTerm, iTerm2, and tmux control sockets.

2. **Browser context and MCP adapter**
   - Detect the active browser tab URL and title.
   - Attach browser bridge or Chrome DevTools MCP servers automatically through ACP `NewSessionRequest.mcp_servers`.

3. **Built-in Accessibility (`AXUIElement`) GUI action layer**
   - Inspect native control trees and execute safe clicks or keystrokes inside Haru with per-app hardware-click confirmation gates.
   - Support declarative per-app CLI and MCP routing rules.

4. **Native full-duplex voice and continuous `SCStream` visual cadence**
   - Add on-device voice activity detection (`VAD`) for speech barge-in.
   - Replace one-shot speculative captures with a decoupled `SCStream` delta-frame cadence.
