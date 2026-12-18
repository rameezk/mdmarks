# `open` reuses an existing tab before launching

Launching a Bookmark that is already open used to add another tab every time, so frequently used Bookmarks piled up as duplicate tabs. `open` now first asks the Space's browser for its open tabs and, if one already shows the Bookmark, switches to it instead of launching. A future reader will wonder why this ignores profiles, why it matches loosely, and why every failure is silent - this ADR records why.

## Decisions

### On by default, Chromium-family only

`reuse_tab` defaults to `true` on every Space. It only takes effect where mdmarks knows the browser is Chromium-family - a configured `chromium_support_dir`, or `"Google Chrome"` - because that family ships the same AppleScript dictionary (`windows`, `tabs`, `URL`, `active tab index`). Safari, Firefox and Space-less (LaunchServices default) Bookmarks launch as before. `reuse_tab = false` opts a Space out.

### Tabs are read and focused through `osascript`

One `osascript` call lists every window's tabs as `window id, active tab index, tab index, url` lines, in window order (frontmost first). It returns nothing without touching the browser when the browser is not running, so looking never launches it. A second call sets the matched tab active, raises its window and activates the app. The window is addressed by id, not position, so a window reordered between the two calls is still the right one.

### A tab matches on page identity: normalized url without the fragment

A tab shows the Bookmark when both urls are equal after the ADR-0003 normalization with the fragment dropped first. Scheme, `www.`, trailing slash, tracking params and `#section` differences are the same page. A deeper path, a different query value or a different path case is a different page and launches.

When several tabs match, the frontmost window wins, and within a window its active tab, then the lowest tab index.

### Profiles are ignored when matching

The AppleScript dictionary does not expose which profile a window belongs to, so a match in any profile is reused. The Space's profile still decides where a new tab lands when nothing matches. In practice Spaces keep work and personal urls apart, so the same url open in two profiles is rare, and landing on the other profile's tab still shows the page asked for.

### Every failure falls back to launching

Browser not running, the macOS automation permission denied, a script error, or the window closing between the two calls - all fall back to the existing launch. Reuse can only ever save a tab; it never stops a Bookmark from opening. Stdout says `Switched to` instead of `Opening` when an existing tab was used.

### Amendment: a Bookmark's prefix widens what counts as the same page

Some sites are one place reached through many urls - a GitHub project board's views (`/views/2`, `/views/4?pane=issue&...`) are the same board. A Bookmark's optional `reuse_tab_prefix` frontmatter field covers them: any tab under the prefix is reused, exact-page tabs first. Matching stays on whole path segments, and the strict page rule remains the default, so two repos in one GitHub org never share a tab unless a Bookmark says so. A prefix that is not a url, or that does not cover the Bookmark's own url, is an error rather than silently matching nothing.

The prefix first lived in a top-level `reuse_tab_prefixes` config list. It moved to frontmatter because prefixes are work and client urls, and config is typically kept in dotfiles that are often public, while the Store is private and already holds the Bookmark's full url. Frontmatter also takes effect on save, with no config rebuild, and keeps everything about how a Bookmark opens in its own file. The cost - a prefix shared by several Bookmarks is repeated in each - is accepted.

## Alternatives rejected

- **Opt-in per Space.** Duplicate tabs are the common annoyance, and the fallback makes the behaviour safe, so it earns being the default.
- **Match the profile through window titles** (Chromium appends the profile name to the accessibility title). Depends on window title formatting and an accessibility permission, for a case that rarely happens.
- **Exact or prefix url matching.** Exact misses tabs whose fragment or tracking params moved; prefix reuses a deep page when the Bookmark is a section root.
- **Leave it to a browser router such as Velja.** Routers pick the browser and profile and can rewrite the url, but they hand off to the browser, which always opens a new tab.

## Consequences

- The first reuse from a given app (Terminal, Alfred) triggers the macOS "wants to control <browser>" prompt once. Denying it silently keeps the old launch behaviour.
- `open` costs one extra `osascript` round-trip (~0.2s with 60 tabs open) on Chromium Spaces.
- The `Launcher` seam grows `open_tabs` and `focus_tab`, so tests drive tab reuse without a real browser.
