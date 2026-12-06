# Browser surfaces

## Native macOS device browser

The RNDR-based native app has a **Browser** destination (the globe icon).
This is the device browser, not a workshop-owned or agent-controlled browser
world. If hidden by your saved navigation layout, enable **Browser** in the
existing navigation editor.

- Use **+** for a new tab, select a tab to return to it, or **×** to close it.
  The tabs sit in the window's title bar, above the toolbar. In a Workspace
  pane they sit above the toolbar instead, once a second tab is open.
  Closing the last tab leaves a fresh blank tab, which shows **Where to?**
  instead of an empty page. Up to 16 tabs can stay open; tabs can be dragged to
  reorder; overflow controls appear when they no longer fit.
- Enter an HTTP(S) address or a search and press **Enter**. Bare domain
  names use HTTPS; `localhost:port` and `127.0.0.1:port` use HTTP. Searches use
  Google. Custom schemes, local-file addresses, and embedded URL credentials
  are refused by the address bar.
- **Back**, **Forward**, **Reload**, and **Stop** operate on the selected tab.
  Reload switches to Stop while loading, and unavailable history controls are
  disabled. Routine status text stays out of the toolbar; errors remain visible.
  Navigation updates the address when you are not editing it. A thin bar sweeps
  under the toolbar while a page loads; with the system's reduced-motion setting
  on, it stays still.
- At rest the address shows just the site, such as `rust-lang.org`, after a
  padlock for HTTPS or a warning mark for plain HTTP. Click it to see the whole
  address, already selected so typing replaces it. Pressing **Enter** sends it
  and the address returns to the site's name.
- A link that opens a new window, such as one marked to open in a new tab,
  opens in a new tab right after the page, in front. Only web addresses open
  this way. With 16 tabs already open, it opens in the same tab.
- Web links in Chat and Notes open here. A link already open in a tab brings
  that tab forward instead of opening it twice. If the browser can't come
  forward, for example while a note has unsaved changes, the link opens in
  your default browser instead. Right-click a link in Chat and choose **Open in
  default browser** to use it anyway. Mail links always go to the system.
- Keys, while the browser is in front (⌘ on macOS, Ctrl elsewhere). The
  ⌘ keys work while you type in the address:

  | Key | Does |
  |-----|------|
  | **⌘L** | Edit the address |
  | **⌘T** / **⌘W** | New tab / close the tab in front |
  | **⇧⌘T** | Reopen the last closed tab where it was (up to 20 are kept) |
  | **⌘R** / **⌘.** | Reload / stop loading |
  | **⌘[** / **⌘]** | Back / forward |
  | **⌘1**–**⌘8**, **⌘9** | That tab; **⌘9** is always the last |
  | **⌃Tab** / **⌃⇧Tab** | Next / previous tab, wrapping around |
  | **Esc** | Stop editing the address and put the site back, close find, or stop loading |
  | **⇧⌘A** | Ask Medousa about the page in front |
  | **⌘F** | Find in the page |
  | **⌘G** / **⇧⌘G** | Next / previous match |
  | **⌘+** / **⌘−** / **⌘0** | Zoom the page in / out / back to actual size |

  Closing the tab in front brings forward the one that took its place.
- Hovering or clicking the toolbar leaves the page in place: button hints
  appear beside their buttons, and clicking the address keeps the page.
  Menus, hints and suggestions that reach over the page, such as a tab's
  menu, are drawn on top of it, so the page stays up while you use them.
  Clicking into the page closes an open menu.
- Tabs keep their page state when switching destinations.
- <a id="browse-beside-a-chat-or-review"></a>**Browse beside a chat or
  review.** In **Workspace**, split a pane and choose **Browser** from **Open
  or create…**. The browser comes into that pane with its tabs, toolbar and
  keys, and web links you follow in the chat beside it open there instead of
  switching to the Browser destination. There is one browser: going to the
  **Browser** destination brings it back there, and returning to Workspace puts
  it back in its pane. The page is hidden
  while another destination or a dialog is in front, so it cannot cover or
  take the keys from them.
- **Ask Medousa about this page** (the sparkles button beside **+**, a tab's
  menu, or **⇧⌘A**) opens a new chat that starts with the page's title and
  address, ready for your question. Only the title and address go into the
  chat; the browser does not read the page for Medousa.
- **Find in page** (**⌘F**) opens a bar under the toolbar and searches as you
  type, ignoring case and wrapping at the end. **Enter** and **⇧Enter**, the
  arrow buttons, or **⌘G** and **⇧⌘G** move between matches; **No matches**
  says when there are none. **Esc** or **×** closes the bar. Switching tabs
  searches the page now in front. WebKit does the searching; the page runs no
  script for it.
- **⌘+** and **⌘−** zoom the page in front, and **⌘0** returns it to actual
  size. Each tab keeps its own zoom for as long as it stays open, and the
  address shows it, such as **125%**, when it isn't actual size. Click that to
  reset. Elsewhere in Medousa, and on a new tab, the same keys still zoom
  Medousa's reading text.
- Your tabs come back after quitting. Each one loads when you first show it,
  so reopening Medousa doesn't load them all at once.
- As you type in the address, suggestions drop down from it over the page,
  which stays in place behind them: going to the address or searching for
  what you typed first, then tabs already open (**Switch to tab**), then pages
  from your history. Use **↑** / **↓** to choose and **Enter** to open, or
  click one; **Esc** puts the address back, and clicking into the page closes
  them. They follow your look in **Settings → Preferences**, like Medousa's
  menus: frosted over the page when menus are frosted, solid when they are
  solid or when the system asks for reduced transparency.
- A new tab shows the sites you visit most and up to five recently closed
  tabs. **Clear history** forgets both.
- History, open tabs and closed tabs are kept only on this device, in
  Medousa's config folder (`native-browser.json`). They are never sent to a
  workshop. Up to 1,000 pages are kept, oldest let go first.
- Downloads require a native save dialog. Uploads require choosing local files
  in a native file dialog. Cancelling selects no files or download destination;
  requests from inactive/covered tabs are cancelled. These are files on the
  device running Medousa, not the selected workshop's disk.

Ordinary browsing uses RNDR's `Browser`; saved HTML artifacts continue to use
its separate isolated `ArtifactPreview`. No workshop transport credentials,
Medousa command bridge, or agent browser-tool access are installed in a page.
The `native-browser` Cargo feature can be built independently of the private
WebKit artifact feature. Unsupported builds show an explicit unavailable state.

This initial native view does not implement workshop-world selection or host
JavaScript evaluation. Find and page zoom are macOS only.
Sites see the browser as the Safari installed on this Mac, so they serve their
full pages. It shares nothing else with Safari: you sign in to sites here
separately, and Safari's cookies and history are not read.
Login persistence follows the RNDR backend and needs native interactive
validation; this is not full Tauri-browser parity.


## Choose where a governed browser runs

In Medousa's **Browser** view, open the browser-world selector and choose the
workshop that should own new browser worlds. Only paired workshops that
advertise an authorized isolated-browser driver appear. You can then reopen a
world on that workshop or create a private or saved browser there.

An open world stays pinned to the workshop that created it. Changing the
workshop selector changes where the next world is opened; it does not move or
silently recreate the active world. If that workshop goes offline or loses
authorization, Medousa keeps the exact choice visible and reports the failure
instead of falling back to another machine.

Choose **Device browser** when you want the ordinary browser on the phone or
computer running Medousa. Device browsing and workshop-owned browser worlds
remain separate because they have different cookie, passkey, recovery, and
policy authority.

## Review world activity

Open **Settings → Runtime Controls → World activity → Review activity** to see
the newest governed browser and computer events on the active workshop. The
list combines human, Medousa, Bot, worker, peer, and system activity in one
causal order. Open an event to inspect its authority, world revision, driver,
intent, checkpoint, recovery requirement, and compensation boundary. A
compensation note describes whether no correction is needed, a new
domain-specific action may be considered after reconciliation, an operator must
decide, or no compensation is available. It never means Medousa will silently
reuse the old action or authority.

Use the **Evidence** filter to focus on failures, interrupted or uncertain
outcomes, sensitive effects, and actions that required operator confirmation.
This view contains bounded metadata and redacted summaries, not page contents,
typed values, screenshots, credentials, or reusable permissions. If the list
says earlier activity is hidden, it remains in the workshop's bounded ledger.

## Medousa for Chromium browsers

Medousa for Chromium browsers keeps a focused companion beside the page you are
already using. It captures page context only when you ask, so the current tab
stays yours and Medousa gets the smallest useful context for the next turn.

## Install a development build

From the Medousa repository:

```bash
cd integrations/browser
npm install
npm run build
```

Open `chrome://extensions` or `edge://extensions`, enable **Developer mode**,
choose **Load unpacked**, and select `integrations/browser/dist`.

Click the Medousa toolbar icon to open the side panel. The default workshop is
`http://127.0.0.1:7419`.

## Use the companion

- Open the panel from the toolbar or `Ctrl/Cmd+Shift+M`.
- Select text and choose **Ask Medousa about this selection** from the context
  menu.
- Use **Ask Medousa about this page** when the whole readable page is the
  useful context.
- Turn off **Include page content** when a question only needs the title,
  URL, or selected text.
- Click the conversation title for history, switching, naming, and deletion.
- Use **Stop** to release an active response, or **Copy** beneath a settled
  answer to move it elsewhere.

Captured page context is attached as structured turn metadata; conversation
history displays only what you typed.

When Medousa needs fresh page state, the browser companion serves the
read-only `browser_page_snapshot` client tool from the active tab. The page
never becomes a passive background feed: the daemon requests a snapshot during
the turn, and the extension returns only the bounded title, URL, selection, and
readable text it can capture at that moment.

Advanced workshop work still belongs in Medousa Home. The browser companion is
the quick, contextual place to ask, understand, draft, and continue.

## Connect a paired workshop

Open the gear in the side panel and enter the workshop URL. Supply a bearer
token only when the workshop requires one. The extension asks for permission
for that remote origin when you save it; local daemon access is included by
default.

If the panel says the workshop is unavailable, confirm the daemon is running
and that the URL is the daemon endpoint, not the MCP gateway (`:7420`) or local
inference endpoint (`:7421`).

If page context shows only **Current page**, reload the unpacked extension and
open it by clicking the Medousa toolbar icon. Then click **Refresh context** or
send a prompt; Chrome grants page access from that explicit action, and the
companion can request the current site's optional permission if necessary.

### Bring a page into Create

The page menu's **Import into Create** opens the visual import dialog. Choose a
running managed workshop browser or open the page URL in a new one. Choose a full page as stacked editable frames, or a single viewport.
Use **View original** in Create to peek at a captured screenshot while redesigning. It does not copy the current Home browser's session or live state.
See [Create and Code](create.md#move-between-create-and-code) for importing,
refining, and explicitly sending a frame back to its Code project.
