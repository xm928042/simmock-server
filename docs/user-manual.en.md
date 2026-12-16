# User manual

> Status badges: `[Implemented]` the feature is usable; `[Partial]` the core works, details are pending; `[Planned]` not built yet.

> This manual tracks each release; the actual pages are the source of truth for behavior.

> Icon convention: every <kbd>?</kbd> icon in this document opens the manual in the UI and jumps to the section for the current feature.

---

## 1. Terminology (terminology)

| Term | Meaning |
|------|------|
| Project | A set of mock APIs. In the URL it appears as `/mock/{project_code}/...`; the project code is the URL namespace |
| Directory | A hierarchy inside a project, purely for organization, with no effect on matching |
| API | One `method + path` definition, e.g. `GET /users/{id}` |
| Response template | Several response samples under the same API; routed by "match conditions", or used as the default fallback (without an explicit default, the template with the smallest ID takes over as the default) |
| Match conditions | Equality / regex / existence assertions over the four groups Header / Query / Path / Body, deciding which template is hit |
| Template body | The template's response body; it may contain `${...}` expressions and JSON directives such as `$if / $set / $switch / $raw` (array loops use `${repeat(...)}`) |

---

## 2. Quickstart (quickstart)

Get your first mock API running in three minutes:

1. Create a project: open the project list → Create project, set the code to `demo`.
2. Open the workbench: click "Workbench" for that project.
3. Create an API: click "New API", fill in the path (e.g. `hello`; the leading `/` is optional) and API name, then click "Create".
4. Write a template: enter the following in the editor on the right and click save:

   ```json
   { "hello": "${request.query.who || 'world'}" }
   ```

5. Send a request to verify:

   ```bash
   curl 'http://<platform-host>/mock/demo/hello?who=alice'   # local dev is http://localhost:5173
   ```

   A response of `{"hello":"alice"}` means success.

## 3. Workbench (workbench)

The workbench is split into top and bottom areas:

- **Top bar**: project name + New directory / New API / More dropdown
- **Left**: directory tree + API list; right-click to create / rename / move
- **Right**: API detail, including header info, the template list, and the template editor
- **"More" dropdown** (visible to owners and members only): Export / Import / Data bank / Auto-collapse the tree after selecting an API

**The API directory and the response template list can both be collapsed**: click the collapse button to the right of
the pin icon in the panel header and a thin vertical line stays in its place. Hover the line for a **temporary preview**
(it collapses again when the pointer leaves); click it to **pin the panel open**, then click the first pin icon in
the header to unpin. When the workbench container is narrower than 1120px (including when the AI assistant squeezes
the editor), both panels turn into **floating overlays**: click the line to open, click the mask or press Esc to close,
and the editor is no longer squeezed.

The leftmost global rail has three groups:

- **Entry**: Projects
- **Current project**: Workbench / Global variables / Assets / Call logs / Call statistics / Project settings
- **Global**: Audit log / User management (administrators only) / System settings (administrators only) / User manual

The **global search** at the top of the rail finds projects, APIs (path and name), template names (the keyword must also hit the parent API's path or name) and log IDs;
results are grouped into four sections. Use ↑/↓ to move, Enter to open, Esc to close.
The box is hidden when the rail is narrow (collapsed manually, or viewport width <960px).

The account area at the bottom of the rail opens a menu with "Personal center" and "Sign out".

## 4. APIs and templates (api-and-stubs)

One API can host several templates. Rules:

- Each template has optional "match conditions"; matching is decided by the routing mode at the top of the template (all must match / any may match)
- A default template whose conditions are all empty is a pure fallback; a default template that carries conditions must still satisfy them to be selected (see 5.2)
- **When there is no explicit default, the template with the smallest ID automatically takes over as the default**
  ("the first one is the default"); the same applies after deleting the default — the remaining template with
  the smallest ID takes over. The stand-in's condition evaluation is identical to a real default
- When several templates match, the best one wins by **condition precision**; on a tie, non-default wins, then drag order (see chapter 12)

### 4.1 Save and switch (stub-save)

After editing a template you **must click save** for the change to take effect. Switching to another template or API with unsaved changes raises a confirmation dialog.

### 4.2 Version history and rollback (stub-versions)

The "More" dropdown in the response template editor's toolbar has "Version history" (clock icon). Every save records a snapshot automatically.
Identical content is not recorded twice, and each template keeps the latest **50** versions. If you break something, you can get it back.

The version list (newest → oldest) shows: version / source / author / time / status code / body character count.

**Source labels**:

| Label | Meaning |
|------|------|
| Created | First creation |
| Manual save | Save clicked in the editor |
| AI apply | Saved by the AI assistant's "Save and Try It / Fill in and save" |
| AI steps | Saved when an AI task writes pre-/post-steps; the UI shows the raw source key `ai_v2_steps` |
| Rollback | A rollback operation (the rollback itself is also recorded) |
| Drift baseline | Recorded automatically when the DB content differs from the latest version snapshot |

**View**: click "View" for a read-only detail — body (JSON pretty-printed), status code, response format, template name;
click "← Back to list" to return. The body is a code box with line numbers and folding, see §7.10.

**Rollback**: click "Rollback" → confirm → every field of that version is written back to the current template and **saved immediately**. Fields include the body, status code,
response headers, match conditions, pre-steps, delay policy and so on. A "Rollback" version is recorded as well. Therefore:

- A bad edit does not disappear — it is still in the history and can be recovered by rolling back again
- After a rollback the editor is in the "saved" state (it will not falsely report unsaved changes)
- The "AI apply" label distinguishes AI-generated versions, which you can compare against when rolling back

> Try It → "Test send" hits the **saved** template. If you want to verify a change but fear breaking things, first confirm the version history is rollback-able.

### 4.3 Copy curl (copy-curl)

The top of the API detail has a "cURL" button that copies the debug command for the current API in one click. The path placeholder is already filled with `1`, so the copied command works as-is.

### 4.4 Response template code card (template-card)

The response template editor is a dark rounded code card that holds everything in one card:

- **Card header, left**: the response **format dropdown** (JSON / XML / HTML / Text / Asset; switching among the first four
  dispatches Content-Type automatically per §6.1, while "Asset" dispatches nothing. Usage see §7.13).
  This used to be five format pills; now that it is a dropdown it no longer fills a whole row.
- **Card header, right icons** (hover for a tooltip, left to right):
  **Snippet / Function library / Version history** — these 3 used to sit on a **separate row above the card**
  and are now merged into the card header; usage see §4.2, §7.11, chapter 8. AI generation is entered from the global assistant at the bottom right.
  Next come the editor actions (of which Format and Delete template appear only when you have write access):
  1. **Format**: JSON templates are indented with 2 spaces (when `${...}` makes the JSON invalid it only trims and does not error);
     XML / HTML reuse formatXml to indent by level (leaf nodes collapsed onto one line), Text only trims leading and trailing whitespace.
  2. **Copy**: copies the whole template; when the template is empty (or only whitespace) it shows "Template is empty" and copies nothing;
     if copying fails it shows "Copy failed, please copy manually" without blocking editing.
  3. **Zoom**: opens a 90%-wide dialog for editing (see "Zoom editing" below).
  4. **Word wrap ⏎**: toggles editor word wrap, off by default. When off, overlong lines scroll horizontally.
     The state is remembered per project and survives reloads. Both the in-card editor and the zoom-dialog editor follow it.
  5. ~~Try It~~ → **moved to the right side of the tab row** (see the note below).
  6. **Delete template**: after a second confirmation it clears the template content; you must click save for it to take effect, and it can still be recovered from version history (see §4.2).

> The response tab merges "Response headers / Response body" into **one dark card**: the tabs sit in the card header, and the format dropdown and
> live preview appear only under "Response body"; under "Response headers" only the two sample-level icons **Version history / Try It** remain,
> while editor icons such as Snippet / Format / Copy / Zoom / Word wrap / Function library are **hidden**.
>
> **The "Try It" button sits on the right side of the tab row** (the far right of the match conditions / response / pre-steps / post-steps row),
> and is clickable under all four tabs — while filling in match conditions you can still fire a real request to verify them (see §9.1).

> It used to be an icon in the response card header, visible only under the "Response" tab, so it was unreachable while editing conditions.

### 4.4.1 How "all must match / any may match" actually works (match-all-vs-any)

The dropdown to the right of the match conditions card title decides **how multiple conditions relate**; `example.match_mode` is the source of truth:

| Mode | Rule | Example: Header `a=1`, `b=2`, Query `c=3` |
|---|---|---|
| **All must match (AND, default)** | **Every** declared condition must hold (Header + Query + Path + Body counted together) | Matches only when a=1 **and** b=2 **and** c=3 |
| **Any may match (OR)** | The four groups are **counted together**, and **any single** condition matching is enough | a=1 alone matches (b and c need not hold) |

> ⚠️ Common misunderstanding: "any may match = all headers match **or** all query params match". **It is not**.
> It flattens every condition and takes the OR; one match is enough.

After a match there is still **precision ordering** (who wins when one request hits several templates):
under `all` it compares "condition count → strong constraints (equals/regex) → total value length";
under `any` it compares "matched count → strong constraints → total value length"; larger wins.

> The match conditions card and the response card are now **both dark cards**; the match conditions tabs are Header / Query / **Path** / Body,
> where **Path appears only when "route matching = path parameter"** (under other match types the backend does not parse it,
> so Path conditions can never take effect, hence they are simply not shown).
> Both it and the two response sections (response headers / response body) are **underline tabs**, switchable with ←/→/Home/End.
- **Card body**: the Monaco template editor (dark theme: key / string / variable coloring, gray line numbers; supports code folding and red squiggles from validation).
- **Live preview embedded at the card bottom**: a `▾ Live preview` bar; clicking the title collapses (`▸`) / expands it, and the collapsed state is remembered per project. The body has line numbers and fold triangles; see §7.10 for how it looks.

**Empty template hides the preview**: when the template is empty (whitespace-only counts as empty) the whole preview bar disappears. That is normal, not a fault.
The preview comes back once you enter content. An empty template also skips the preview's backend call.

**Zoom editing**: the dialog holds a second editor that syncs both ways in real time with the in-card editor.
Type one character on either side and it appears on the other immediately. Closing the dialog loses nothing.
Note that **undo history is independent**: `Ctrl/Cmd+Z` in the dialog only undoes changes made in the dialog since it was opened.
Cursor position and fold state are independent too and do not sync across instances. If you type on both sides at once the last sync wins, so edit one side at a time.
The dialog is subject to the same 5s render budget and 1MB output limit. Press `ESC` or click `×` to close.

**Zoom preview**: the right end of the preview bar's title row has a "Zoom" icon (⤢); click it to spread the preview into an 88vw × 84vh overlay
whose content comes from the same source as the in-card preview and updates live as you edit; click the same icon again to collapse it.
The overlay has **three** ways to close, any one of them works: the `×` at the top right, clicking the gray mask outside the overlay, or pressing `ESC`.
(Fixed 2026-10-22: previously the top-right `×` icon failed to load and the overlay looked like it "had no close button",
leaving clicking the mask as the only way out; now `×` displays correctly and `ESC` has been added.)

**Errors show directly in the preview bar**: when template rendering fails, the preview bar shows the error in red, including the line position. No separate panel.
For a pure JSON syntax error, after the auto-sniff text fallback the bar does not turn red — only the editor squiggle shows.
Validation warnings appear as a small amber list and can show up together with errors. The editor squiggles stay unchanged.

---

### 4.5 Upstream fallback and recording (fallback-upstream)

The project setting "upstream fallback" can forward requests that hit no mock to the real service, which suits a gradual migration where you mock part of the API surface and pass the rest through.

- Off by default; when on, fill in `base_url` (may include a path prefix such as `https://api.example.com/v1`), timeout 1–30 seconds.
- It only handles `/mock/{project code}/...`; both unmatched APIs (404) and matched APIs without a usable template (406) try the upstream.
- Security boundary: only http(s) is allowed and credentials in the address are forbidden; redirects are not followed; headers such as `Authorization`/`Cookie`/`Host`/`Content-Length` are stripped (unless explicitly configured in the passthrough headers); internal addresses are rejected by default and are governed uniformly by the system "Outbound security" policy (allow internal addresses and match the allowlist; env fallback `SIMMOCK_OUTBOUND_ALLOW_PRIVATE` and `SIMMOCK_OUTBOUND_ALLOWLIST`), with no redundant per-project toggle.
- Upstream responses are capped at 2MB; beyond that they are truncated and carry `X-Mock-Truncated: 1`; successful responses carry `X-Mock-Fallback: upstream`, and failures uniformly return 502 `upstream_unavailable` (the upstream error page is not dumped).
- With "record misses" on, if a request hits an existing API but no template, the upstream response is recorded as that API's **default template** (labelled "Recorded"), idempotent per API + status code + body; unmatched APIs are skipped (create the API first, then record).
- "Record as template" in the log detail manually records the response of any log entry that has an `api_id` as a default template; clicking repeatedly does not create duplicates. If the log detail shows a masked copy (for example, a secret displayed as `***`), recording asks for a second confirmation before publishing the unmasked original; callers of a public project can then read that template directly.

```bash
# project config example (PUT /api/v1/projects/1)
{"fallback_upstream":{"enabled":true,"base_url":"https://api.example.com","timeout_s":10,
 "headers":{}},"record_misses":true}
```

### 4.6 AI usage and cost (ai-usage)

- After each successful unified AI-assistant generation, the platform normalizes the upstream `usage` into prompt/completion/total tokens and records it in `simmock_ai_usage`; a failure on this side channel does not affect generation.
- Cost is still computed from the prices stored on a config; the personal AI settings no longer show price fields. When no price is stored, that call's cost is summed as 0 — no error, no notice.
- `GET /api/v1/projects/{id}/ai/usage?days=30` returns call count, tokens, cost and a per-model breakdown. The UI has no usage dashboard yet; call this endpoint when you need the numbers.
- Template and SQL generation both go through `POST /api/v1/projects/{id}/ai/assistant/stream`: the SSE stream first sends `open`, then `delta` chunks, and finally `done` (with the full result). **Note**: the upstream protocol still returns the whole payload at once, not token-level streaming; it fixes the blank screen during long generations, not first-token latency.

### 4.7 Collaboration: comments, version diff, optimistic locking (collaboration)

- **Comments**: `GET/POST /api/v1/projects/{id}/comments?api_id=&example_id=`; comments can hang off an API or a template; posting requires project membership (viewers and public-project guests cannot write), and deletes by non-members uniformly return 404 to prevent enumeration by id; `DELETE /api/v1/comments/{id}` may only be done by the author, the project owner or a platform admin. Body 1–4000 characters, the list returns at most the latest 200. The "Comments" button at the top right of the template editor opens a drawer for posting and deleting.
- **Version diff**: `GET /api/v1/examples/{id}/versions/{base}/diff/{target}` returns `changes[]` (field/base/target) listing only the fields that differ; each row in the version history dialog has a "Compare" button that shows the left/right field differences.
- **Optimistic locking**: `PUT /api/v1/examples/{id}` supports `If-Match: "<version>"` (also accepts `W/"..."`). The version number is the `latest_version_no` counter on the example row (the single source of truth since 0072; normally equal to the latest `ExampleVersion.version_no`); a mismatch returns 409 and reports the current version. Successful responses carry `ETag: "<new version>"`. Without `If-Match` the old behavior (last-write-wins) is preserved for existing callers.

For creating, matching and debugging multi-protocol APIs (GraphQL / SSE / WebSocket / gRPC), see Chapter 24 (multi-protocol).

---

## 5. Match conditions (match-conditions)

Match conditions have two layers: API-level path matching decides which API is hit; template-level condition matching decides which template is routed to within the same API.

### 5.1 API-level match types (match-types)

An API's path supports four match types, chosen in the dropdown at the top:

| Match type | Description |
|----------|------|
| Exact | The URL path must be exactly equal |
| Path parameter | Use a `{param}` placeholder; parameters are injected into `path_params` |
| Contains | The request path matches as soon as it contains the API path substring |
| Regex | The whole path is run as a Python regex with `re.fullmatch` |

**Match priority**: exact > path parameter > contains > regex; within the same type, the larger priority number wins.

#### Detailed examples

**Example 1: exact match**

API config: `GET`, path `/orders/list`, match type `Exact`

| Request path | Match | Description |
|----------|----------|------|
| `/orders/list` | ✅ match | Path is exactly equal |
| `/orders/List` | ❌ no match | Case differs |
| `/orders/list?page=1` | ✅ match | The query string does not affect path matching |
| `/orders/list/123` | ❌ no match | The path has an extra segment |

**Example 2: path parameter**

API config: `GET`, path `/orders/{id}`, match type `Path parameter`

| Request path | Match | Extracted path_params |
|----------|----------|---------------------|
| `/orders/123` | ✅ match | `{ id: "123" }` |
| `/orders/abc` | ✅ match | `{ id: "abc" }` |
| `/orders/` | ❌ no match | `{id}` requires at least one non-`/` character |
| `/orders/123/items` | ❌ no match | The path has an extra segment |

> In a template, read the value with `${path_params.id}`, e.g. `"orderId": "${path_params.id}"`.

**Example 3: contains**

API config: `GET`, path `/orders`, match type `Contains`

| Request path | Match | Description |
|----------|----------|------|
| `/api/orders` | ✅ match | `/orders` is a substring |
| `/orders/123/items` | ✅ match | `/orders` is a substring |
| `/orders` | ✅ match | Fully contained |
| `/users` | ❌ no match | Does not contain `/orders` |

**Example 4: regex**

API config: `GET`, path `/ord-(?P<cat>\d+)`, match type `Regex`

| Request path | Match | Extracted path_params |
|----------|----------|---------------------|
| `/ord-42` | ✅ match | `{ cat: "42" }` |
| `/ord-999` | ✅ match | `{ cat: "999" }` |
| `/ord-abc` | ❌ no match | `\d+` does not match letters |
| `/ord-` | ❌ no match | `\d+` requires at least one digit |

### 5.2 Template-level match conditions (stub-conditions)

Routing across several templates within one API: the routing mode at the top of the template decides which conditions must be met.
There are four condition groups, and each group can hold several entries:

- **Header conditions**: match request headers (e.g. `X-Auth`, `Content-Type`; the key is case-insensitive)
- **Query conditions**: match URL query parameters (e.g. `version`, `page`; the key is case-sensitive)
- **Path conditions**: match path parameters (e.g. `id` for the API `/orders/{id}`; the key is case-sensitive;
  shown only for APIs whose path declares a `{param}` placeholder)
- **Body matching**: match request body fields, see "Body formats supported" below

#### Routing mode: all must match / any may match

- **All must match (default)**: every checked condition must hold at the same time for the template to be hit (AND).
- **Any may match**: any one checked condition matching is enough to hit (OR); with several matches it still sorts by "condition precision"
  and takes the best (more matched conditions, stronger constraints, longer values win).

A default template whose conditions are all empty is a pure fallback (every request hits it); **a default template that carries conditions must also
satisfy them per the mode to be selected**, otherwise the engine moves on to the next default or returns "no usable template".
Open the "Try It" drawer on the right to run a match test and verify the conditions are configured correctly.

#### A single condition: checked = active / unchecked = kept but inactive

Each match condition has a checkbox in front of it that switches just that one entry:

- **Checked (default) = active**: participates in match judging and precision ordering.
- **Unchecked = kept but inactive**: the field name, operator and value all stay in the template, they just do not take part in matching;
  check it back whenever you like, nothing is discarded.
- In all-must-match mode, unchecked conditions are not required to hold; in any-may-match mode an unchecked condition does not count as a match
  even if its value happens to fit, and is not counted for precision. The "condition count" in precision only counts checked conditions,
  so "many conditions, most unchecked" will not beat a genuinely precise template.
- Unchecking every condition in a group is the same as that group not existing. If all four groups of a non-default template are
  unchecked it equals an unconditional copy template, which per the existing rules is not selected and will not swallow the default fallback.
  Exception: when the API has no explicit default, the template with the smallest ID is the default fallback itself and takes part
  in selection even with all conditions empty. In that case check at least one back, or make it the default template.
- An unchecked `matches` regex is not validated at save time; checking it again and saving validates it again.

> Storage: the `enabled` field on the condition object; false means unchecked. Old data without the field
> is treated as checked; no migration is needed.

> The match condition value input supports static variable coloring and hover preview. Only known prefixes such as `${function()}`, `vars.global`, `request` get colored,
> unknown ones show as-is. The edit entry points are the match / response / pre-step tabs.
> Before matching, `${vars.global.*}` / `${vars.interface.*}` are resolved and **the current value is compared with the configured operator** — not the literal text.
> An undefined variable makes that condition fail, and the dry run names the variable as "undefined". Match conditions resolve
> only `${vars.global.*}` / `${vars.interface.*}`; any other `${...}` (for example `${request.query.id}`) is an invalid reference:
> the condition fails and the dry run reports an invalid expression, but it does not block this send or the dry run.
> To output a literal `${...}`, write `$${...}`. Response-header rendering follows different rules: known items are rendered
> and everything else passes through as-is (see §6.2).
> "Try It" resolves the variables in its own request fields (path / headers / query / body) before sending; a missing value
> or invalid reference is highlighted and blocks both sending and the dry run.

#### Operators at a glance

The Header / Query / Path / Body groups all use the same set of operators:

| Operator | UI label | Value input | Description |
|------|------|----------|------|
| `equalTo` | Equals | Shown | Exactly equal; a case-insensitive toggle is available |
| `notEqual` | Does not equal | Shown | The opposite of equalTo; a case-insensitive toggle is available |
| `contains` | Contains | Shown | Substring match; a case-insensitive toggle is available |
| `notContains` | Does not contain | Shown | The substring must not match; a case-insensitive toggle is available |
| `matches` | Regex | Shown | Python regex (`re.search` semantics; a match anywhere counts); a case-insensitive toggle is available |
| `exists` | Exists | Hidden | Matches when the field exists |
| `absent` | Does not exist | Hidden | Matches when the field does not exist |

> When a field is missing, every value-comparison operator (including `notEqual` / `notContains`) is judged as not satisfied;
> only `absent` matches on a missing field. An empty string is "present but empty" (e.g. `?q=`), which is not the same as missing.

#### Body formats supported

The request body is recognized automatically in the order **JSON → XML → form**:

- **JSON**: dotted paths (`user.address.city`), array indexes (`items[0]`), JSONPath (`$.data.id`, the `$.` prefix may be omitted).
  Numbers and booleans are converted to strings for comparison; `true` matches `true`, note the lowercase.
- **Form** (`user=alice&pass=123`): write the key directly (e.g. `user`); duplicate keys take the last one,
  consistent with Query.
- **XML**: write the tag path, keeping one level for the root (e.g. `<order><id>1</id></order>` is read as `order.id`);
  repeated tags collapse into arrays (`order.items.sku[0]`); attributes use the `@` prefix (e.g. `user.@role`),
  and the text of a pure-text leaf is available as `#text`.
- **Plain text**: field paths cannot read a value; use **`$raw`** to do a contains/regex match on the whole raw text
 (e.g. `$raw` contains `ERROR`).

> `GET / HEAD / DELETE / OPTIONS` APIs normally carry no body, so the Body matching group is not shown in the UI;
> if a template still has Body conditions, a yellow hint bar appears, and you must switch to the Body tab and remove them one by one with the row-end delete key
> (they are not deleted automatically, to avoid collateral damage; a deletion takes effect only after saving).

#### Detailed examples

**Example 1: equals**

Template config: Header condition → name `X-Tag`, operator `Equals`, value `vip`

| Request header | Match | Description |
|-------------|----------|------|
| `X-Tag: vip` | ✅ match | Exactly equal |
| `X-Tag: VIP` | ❌ no match | Case differs (matches after turning on **Aa** case-insensitive) |
| `X-Tag: vipuser` | ❌ no match | Not exactly equal |
| (no X-Tag) | ❌ no match | Field does not exist |

> Click the **Aa** button at the right of the input to toggle case-insensitive matching; highlighted means on. Once on, both `X-Tag: VIP` and `Vip` match.
> All four groups Header / Query / Path / Body support it, for every value-comparison operator except exists/absent, including regex.

**Example 2: does not equal**

Template config: Query condition → name `version`, operator `Does not equal`, value `v1`

| Request query | Match | Description |
|------------|----------|------|
| `?version=v2` | ✅ match | v2 ≠ v1 |
| `?version=v1` | ❌ no match | v1 = v1, so "does not equal" is not satisfied |
| `?version=v3` | ✅ match | v3 ≠ v1 |
| (no version) | ❌ no match | Field does not exist, not satisfied |

**Example 3: contains**

Template config: Body matching → path `user.name`, operator `Contains`, value `ali`

Request Body:
```json
{ "user": { "name": "alice" } }
```
→ ✅ match (`alice` contains `ali`)

Request Body:
```json
{ "user": { "name": "bob" } }
```
→ ❌ no match (`bob` does not contain `ali`)

**Example 4: does not contain**

Template config: Body matching → path `user.name`, operator `Does not contain`, value `admin`

Request Body:
```json
{ "user": { "name": "alice" } }
```
→ ✅ match (`alice` does not contain `admin`)

Request Body:
```json
{ "user": { "name": "admin-user" } }
```
→ ❌ no match (`admin-user` contains `admin`)

**Example 5: regex**

Template config: Header condition → name `X-Uid`, operator `Regex`, value `^u-\d+$`

| Request header | Match | Description |
|-------------|----------|------|
| `X-Uid: u-123` | ✅ match | Matches `^u-\d+$` |
| `X-Uid: u-abc` | ❌ no match | `\d+` does not match letters |
| `X-Uid: x-u-123` | ❌ no match | `^u` requires it to start with u |

**Example 6: exists**

Template config: Body matching → path `user.address.city`, operator `Exists` (the value input is hidden)

Request Body:
```json
{ "user": { "address": { "city": "Wuhan" } } }
```
→ ✅ match (`user.address.city` exists)

Request Body:
```json
{ "user": { "name": "alice" } }
```
→ ❌ no match (the path `user.address.city` does not exist)

**Example 7: absent**

Template config: Header condition → name `X-Auth`, operator `Does not exist` (the value input is hidden)

| Request header | Match | Description |
|-------------|----------|------|
| (no X-Auth) | ✅ match | Field does not exist, condition satisfied |
| `X-Auth: token123` | ❌ no match | Field exists, so "does not exist" is not satisfied |

> Typical use: one template dedicated to requests that lack the auth header.

**Example 8: combining conditions (AND)**

Template config (routing mode = all must match):
- Header condition → name `X-Tag`, operator `Equals`, value `vip`
- Query condition → name `version`, operator `Equals`, value `v2`

| Request | Match | Description |
|------|----------|------|
| `X-Tag: vip` + `?version=v2` | ✅ match | Both conditions hold |
| `X-Tag: vip` + `?version=v1` | ❌ no match | version not satisfied |
| `X-Tag: free` + `?version=v2` | ❌ no match | X-Tag not satisfied |
| (no X-Tag) + `?version=v2` | ❌ no match | X-Tag not satisfied |

**Example 9: any may match (OR)**

Template config (routing mode = any may match):
- Query condition → name `version`, operator `Equals`, value `v2`
- Query condition → name `debug`, operator `Exists` (the value input is hidden)

| Request | Match | Description |
|------|----------|------|
| `?version=v2` | ✅ match | The first condition holds |
| `?version=v1&debug=1` | ✅ match | The second condition holds |
| `?version=v1` | ❌ no match | Neither condition holds |

**Example 10: path parameter (Path condition)**

API config: `GET`, path `/orders/{id}`, match type `Path parameter`

Template config: Path condition → name `id`, operator `Equals`, value `123`

| Request path | Match | Description |
|----------|----------|------|
| `/orders/123` | ✅ match | Extracts `id=123`, which is equal |
| `/orders/456` | ❌ no match | Extracts `id=456`, which is not equal |

> To give "every other id" a generic response: create another default template with no conditions as the fallback.

**Example 11: form body**

Template config: Body matching → path `username`, operator `Equals`, value `alice`

Request Body (`Content-Type: application/x-www-form-urlencoded`):
```text
username=alice&password=123
```
→ ✅ match (form values are read by key)

**Example 12: plain-text body**

Template config: Body matching → path `$raw`, operator `Contains`, value `ERROR`

Request Body (plain text):
```text
2024-01-01 INFO start
2024-01-01 ERROR boom
```
→ ✅ match (`$raw` does a substring match on the whole raw text)

## 6. Response headers (response-headers)

A template's response headers are merged from two parts:

1. The project-level global response header settings (Project settings → Advanced → Global response headers; a template header of the same name overrides it)
2. The template's own `Response headers` table

**The template wins**: a header of the same name overrides the project-level one.

**A single response header: checked = sent / unchecked = kept but not sent**

Each row of the response header table also has a checkbox in front of it (the same interaction as match conditions):

- **Checked (default) = sent**: the header is returned with the response.
- **Unchecked = kept but not sent**: the field name and value stay in the template (easy to check back at any time),
  but the header does not appear in the response.
- Empty rows are unchecked; entering a field name checks it automatically, clearing the name unchecks it.

> Storage form: an active header is still `"name": "value"`; an unchecked header is stored as
> `"name": {"value": "value", "enabled": false}`. Old data (plain strings) behaves exactly as before.

### 6.1 Automatic Content-Type dispatch (content-type-dispatch)

If the response headers **do not explicitly** set Content-Type, it is filled in automatically from the response template's format label:

| Format | Content-Type |
|------|--------------|
| JSON | `application/json` |
| XML  | `application/xml` |
| HTML | `text/html` |
| Text | `text/plain` |
| Asset | **Not dispatched**. The type is decided by the referenced asset; png / PDF / text are all possible |

Under the "Asset" format, a Content-Type written by hand in the editor is grayed out: at runtime the type is dispatched from the asset's actual type
and overrides the hand-written value. **The row can still be deleted** (the trash icon stays available; deleting clears it):
when the body is a valid asset reference the runtime dispatches from the asset's actual type and never reads this header;
when the body is empty (no asset picked yet) the normal fallback applies.
"Format" is hidden at the same time, along with the other code-editor entries; see §7.13.

### 6.2 Rendering variables in header values (header-value-vars)

A template's own response header values support `${...}` template expressions, rendered against the request context after a match. Examples follow in each item:

- **Auto-detection**: only known items are rendered. It counts as known only when it **starts with a "known namespace name" or a "function-library name" immediately followed by `.` or `(`**:
  only then is it a known item:
  - Namespaces: `request` / `faker` / `path` / `path_params` / `upstream` (`path.id` and `path_params.id` are equivalent),
    `vars.interface.` (interface level: this API's variables), `vars.global.` (project level: variables persisted to the bank)
  - Function-library names: `${random_str(10)}`, `${faker_ar.name()}`, `${faker("en_US").ein()}` all count
  - **A bare name does not count**: `${now}` is not rendered (it needs parentheses or a dot, e.g. `${now()}`)
  Everything else in `${...}` passes through as-is, without evaluation or error. The rule matches editor coloring.
  Bare expressions, string or dict literals and unknown functions all fall under everything else.
- **Platform-controlled header names are ignored**: `Content-Length` / `Transfer-Encoding` and hop-by-hop headers
  (`Connection` / `Keep-Alive` / `Upgrade` / `TE` / `Trailer` / `Proxy-Connection`) are set by the platform itself.
  If a template writes them they are **skipped** (the server logs a warning, no error) — a wrong `Content-Length` would truncate the body
  or hang the client. Case-insensitive.
- **Illegal header names are skipped**: per RFC 7230 an HTTP header name may only contain **token** characters; the following skip that header and log a warning
  (no error, no 500):
  - Newlines `CR`/`LF` (prevents response header injection)
  - **Control characters** (`\x00` / `\x0b` / `\x7f` etc.)
  - **Tab / space / colon**: `X\tY` / `X Y` / `X:Y` get split into two headers or truncated on the client side,
    while the server still returns 200 — "it went out, but what the other side reads is not what you think", so skipping is safer
  - **Non-latin-1 names** (`X-中文`): Starlette raises `UnicodeEncodeError` when encoding header names;
    without skipping, the whole response becomes a 500 and the legal headers are lost with it
  - **Names encodable in latin-1 but not token characters**: empty names, `Xé`, `X\xa0Y`, `X\x85Y` etc.
    The server still sends them, but **the client fails to parse the whole response** (`illegal header line`) —
    it cannot even get the body, while the platform records 200
  - ⚠️ The name check runs **before rendering**: `${...}` inside a skipped header is **not evaluated** (avoiding
    side effects such as `${http_request(...)}` running for free on the unauthenticated hot path)
- **`/mock` platform security headers are enforced by the platform**: the platform adds `Content-Security-Policy: default-src 'none'`,
  `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`.
  Writing these headers in a template gets them overridden by the platform (to stop a mock page from becoming a same-origin script execution environment that steals tokens);
  other custom headers are unaffected.
- **Project-level global headers are not rendered**: the project-level global response header settings stay as-is; only template-level headers are rendered
- **Failure fallback**: on render failure the original text is used, never a 500. If the rendered result or the original text contains newlines (CR/LF) the header is skipped.
  A key name containing newlines skips the header too.
- **Random functions are re-evaluated on every request**: results of `random_*`, `uuid_*`, `faker.*` and so on are not fixed. The editor hover preview only shows a sample value;
  the actual response changes every time.
- **`${vars.interface.*}` requires pre-steps first**: the variables come from the operations captured by the "Pre-steps" tab executed in order; that order is the dependency. See §7.9. `${vars.global.*}` are project-level persisted variables, unrelated to pre-steps, see §7.4.
- **Write-form differences**: expressions in response headers that start with a "known namespace name" or "function-library name" immediately followed by `.` or `(` are rendered
  (including `faker.name()`, `faker_ar.name()`, `faker("en_US").name()`, `path_params.id`) —
  consistent with the list above. Response body templates support full expression semantics, while headers **only** support these forms (bare expressions, literals and unknown functions are not rendered).
- **Non-latin-1 values are skipped**: HTTP headers can only carry latin-1. When the rendered result contains Chinese / Arabic / Japanese and so on
  (e.g. `${faker_zh.name()}`), that header is **skipped** and a warning is logged — no 500 and no mojibake.
  ⚠️ This means headers that **contain non-ASCII**, such as `Location: /中文路径` or `Content-Disposition: filename="报告.pdf"`, are
  **dropped entirely** (per the HTTP spec they should have been encoded first anyway). To send them, **encode them yourself**:
  percent-encode `Location` (`/中文` → `/%E4%B8%AD%E6%96%87`),
  use RFC 5987 for `Content-Disposition` (`filename*=UTF-8''%E6%8A%A5%E5%91%8A.pdf`) —
  once encoded they are pure ASCII and go out fine. Likewise, headers whose value contains control characters (`\x00`/`\x0b`/`\x0c` etc.) are skipped:
  this project deploys uvicorn + **httptools**, and in practice these characters make it **drop the connection** (worse than a 500 —
  the client receives not a single byte). (A tab `\t` is allowed in a **value** but not in a **name**.)

---

## 7. Template syntax (template-syntax)

The response body is a "template" with two modes:

- **JSON mode** (Content-Type is `application/json`): the whole body must be valid JSON. Strings can use `${...}`.
  The object level supports the `$if` / `$set` / `$switch` / `$raw` directives; an array loop is written as **the array's first element being `"${repeat(...)}"`**
  (see §7.5, **there is no `$repeat` object-level directive**).
  ⚠️ A key starting with `$` inside an object **must either be one of the four directives above, or it is rejected as a directive typo** (`unknown_directive`) —
  `$swtich` / `$raww` / `$Repeat` are caught on the spot. Conventional `$` business fields (JSON Schema's
  `$schema` / `$ref` / `$id`, MongoDB's `$oid` / `$date` / `$inc`) are **output as-is**;
  to output any `$` key verbatim, wrap it in `$raw` (its value is not rendered).
  ⚠️ The check **normalizes first**: it strips BOM / zero-width characters, converts full-width to half-width and **folds homoglyphs** (Cyrillic `і` /
  Greek `ο` etc. that look like Latin letters), then trims whitespace and folds case. So `" $if"` (leading space),
  `"\ufeff$if"` (BOM), `"$ＩＦ"` (full-width), `"$іf"` (Cyrillic і) are all **treated as `$if` and rejected**,
  instead of silently being output as data. Real non-Latin business keys (`$цена` / `$ім'я`) are unaffected.
  ⚠️ Several silent wrong-value traps that are easy to hit (the first few **error out**; duplicate keys and dead `$else` branches only warn, because the syntax is legal and the engine still returns 200):
  - `$then` / `$else` **appearing alone** (no `$if` / `$switch` in the same object) → the engine treats it as an unknown directive
    and skips it: `{"$then": {"secret": 1}}` renders as `{}` (**the whole object disappears**)
  - `$set` **not being the first key of the object** → the engine only declares local variables when `$set` is the first key, otherwise it silently ignores it
    (a later `${varName}` then reports "variable undefined", an error that points at the wrong place)
  - Also: when a directive **sits side by side** with normal keys, the engine **returns the directive's result directly** on hitting `$if`+`$then` / `$switch` / `$raw`,
    and the sibling normal keys are silently dropped — the editor flags it in red
  - **Duplicate keys in the same object** keep only the last value (JSON parser semantics); the earlier values are dead content —
    the editor shows a warning (`json_duplicate_key`), and duplicate variable names inside `$set` behave the same way.
    The same key in different objects is valid and unaffected
  - When the **`$else` branch of `$switch` is not last**, every branch after it can never take effect (the engine returns
    immediately on `$else`) — the editor shows a warning (`unreachable_switch_branch`)
  ⚠️ When the body starts with `{` / `[` but is not valid JSON: after falling back to text-mode interpolation it is **still invalid JSON** → error (no more silent pass-through);
  if the fallback result **is valid JSON** (e.g. `{"a": ${request.body.n}}` with an unquoted value), it is output normally.
  But when **the template contains a directive key** (`$if` / `$set` / `$switch` / `$raw`, including typos and keys written with unicode escapes),
  it always errors: the fallback path is text interpolation, where directives are just normal keys and would **output the branch guarded by `$if` as-is**
  (guard defeated + silent wrong value) — far worse than an error.
  ⚠️ The check looks at **the template source**, not the render result: carrying a `$set`-like key in **request data**
  (e.g. `{"payload": ${request.body.payload}}` where the caller's payload happens to contain `$set`) **does not count**,
  and it is output normally — the response body is not re-parsed as a template by the platform.
- **Text mode** (any other Content-Type): only `${...}` string interpolation is supported.

### 7.1 Expressions `${...}` (expressions)

**Input**:
```json
{
  "user_id": "${request.headers['X-User-Id']}",
  "amount":  "${random_int(1, 100)}",
  "at":      "${now_iso()}"
}
```

**Output** (example):
```json
{ "user_id": "u-123", "amount": 42, "at": "2026-06-23T10:00:00Z" }
```

Supported: variable lookup, arithmetic, comparison, string concatenation, built-in function calls (chapter 8).

### 7.2 Request context (request-context)

A template can access all request information directly:

| Expression | Description |
|---|---|
| `request.method` | Request method (GET / POST / …) |
| `request.path` | The matched path (without the `/mock/{project code}` prefix) |
| `request.headers['X-Xxx']` | Request headers; the key is case-insensitive |
| `request.query.foo` | The `foo` in the query parameter `?foo=1` |
| `request.body` | Request body (parsed JSON object; raw text for non-JSON; `null` when empty) |
| `request.raw_body` | The request body **raw string** (always raw text whether JSON or not; `""` when empty) |
| `request.form.foo` | Form field (`application/x-www-form-urlencoded`) |
| `request.path_params.id` | Path parameter (when the API path is `/orders/{id}`, equivalent to `path_params.id`) |
| `request.client_ip` | Caller IP (`""` if unknown) |

**Referencing request body fields in the response** (the most common business logic):

Request `POST /orders`, body:

```json
{"user": {"id": "u-1", "vip": true}, "amount": 99}
```

Template:

```json
{
  "echo_id": "${request.body.user.id}",
  "echo_vip": "${request.body.user.vip}",
  "amount":  "${request.body['amount']}",
  "body_len": "${len(request.raw_body)}"
}
```

**Output**:

```json
{"echo_id": "u-1", "echo_vip": true, "amount": 99, "body_len": 43}
```

Key points:

- The dotted form `${request.body.user.id}` and the index form `${request.body['user']['id']}` are equivalent. When a key contains `-`, spaces or other special characters,
  you must use indexing.
- `request.body` is `null` when the request body is empty, and a raw string for non-JSON payloads. Taking a subfield of `null` or a string reports "variable undefined". Use `default()` as a fallback for missing fields.
- **Missing-field tolerance**: `${default(request.body.num, 3)}` returns 3 when num is missing
  (`default()` works for "object exists but the field is missing")
- ✅ **Field names that collide with dict methods (`items` / `keys` / `values` / `get` …)**: both the dot and index forms **read the field value**
  (the field wins, since 2026-10-16): `request.body.items` and `request.body['items']` are equivalent.
  Only keys containing `-`, spaces or other special characters **must** use indexing.
  (This line used to say "the dotted form returns the method object… use brackets" — that described the pre-fix behavior and is outdated.)
- ⚠️ **The boundary of `default()`: it covers "field missing", not "the namespace does not exist at all".**
  The engine only guarantees that the `vars.interface` / `vars.global` namespaces exist; a custom namespace
  may be entirely absent. Then `${default(vars.my_ns.k, 'N/A')}` **still throws**
  `variable undefined: vars.my_ns` (the attribute lookup step throws; `default()` is an ordinary function with no chance
  to provide a fallback). To cover that you must cover the namespace itself first:
  `${default(vars.my_ns, {}).get('k', 'N/A')}`.
- ⚠️ **Two levels, do not mix them up**: `vars.interface` is **interface level** (this API's variables: values captured during this request by
  pre-/post-steps plus values persisted by this API last time, this request's values win; another API cannot see them);
  `vars.global` is **project level** (persisted in the data bank, shared across APIs). The two do not affect each other,
  and are not an old/new relationship.
- ⚠️ **Old namespaces are hard-cut with no aliases**: the old project-level name (removed 2026-10-13) and the old interface-level name
  (renamed 2026-10-14) report "variable undefined" when written into a template, and **the error text tells you what to change it to**
  — just follow the hint. `default()` cannot cover a missing namespace, so you cannot bypass this with a fallback.
- When a string contains **only a single** `${...}` the original type is kept (e.g. boolean/number); mixed concatenation always converts to string

### 7.3 Local variables `$set` (set-vars)

**Syntax**:

```json
{
  "$set": {"n": "${random_int(1, 5)}"},
  "count": "${n}",
  "list": ["${repeat(n)}", {"index": "${index}"}]
}
```

**Explanation**: `$set` must be the **first key** of the object, its value is a `{variable name: expression}` map; later in the template just reference it with `${n}`.

**Output example** (assuming `random_int` returns 3):

```json
{"count": 3, "list": [{"index": 0}, {"index": 1}, {"index": 2}]}
```

### 7.4 `$if` / `$then` / `$else` (if-then-else)

**Syntax** (note: the value of `$if` is **the expression itself**, do not wrap it in `${...}` again):

```json
{
  "$if": "request.headers['X-Vip'] == 'true'",
  "$then": {"tier": "vip", "discount": 0.2},
  "$else": {"tier": "normal", "discount": 0}
}
```

**Input request** (with an `X-Vip: true` header) → **Output**:

```json
{"tier": "vip", "discount": 0.2}
```

**Input request** (`X-Vip: false`) → **Output**:

```json
{"tier": "normal", "discount": 0}
```

**Key points**:

- Writing `${request.headers['X-Vip'] == 'true'}` in `$if` is **wrong**; it reports "expression syntax error". `${}` is only used in "value" positions.
- When a field referenced by the condition is missing (e.g. no `X-Vip`), it reports "variable undefined" and does **not** go to `$else`. Give a default with `default()`,
  e.g. write `default(request.headers['X-Vip'], '') == 'true'` in `$if`.
- When the condition is false and there is no `$else`, the whole object is removed (it does not appear in the output)
- ⚠️ **`$if` cannot sit side by side with normal keys**. The form below **does not error but is wrong** — `status` and `pay_time`
  are silently dropped, leaving only the contents of `$then`:

  ```json
  {"status": "paid", "pay_time": "${now_iso()}",
   "$if": "request.body.invoice == true", "$then": {"invoice": {"url": "u"}}}
  ```

  To keep those fields, write them into both branches separately (`$if` must be the whole object):

  ```json
  {"$if": "request.body.invoice == true",
   "$then": {"status": "paid", "pay_time": "${now_iso()}", "invoice": {"url": "u"}},
   "$else": {"status": "paid", "pay_time": "${now_iso()}"}}
  ```

- The `$then` / `$else` of `$if` can contain another complete `$if`, **with unlimited nesting depth** (checking one header then another,
  tier then channel and similar combinations all work)

### 7.4b `$if` nesting and condition composition (if-nesting)

**The `$then` / `$else` of `$if` can contain another complete `$if`, with unlimited nesting depth** —
checking one header then another, tier then channel and similar combinations all work:

```json
{
  "$if": "request.headers['X-Region'] == 'cn'",
  "$then": {"currency": "CNY",
            "$if": "request.headers['X-Vip'] == 'true'",
            "$then": {"discount": 0.8}, "$else": {}},
  "$else": {"currency": "USD"}
}
```

**Key points**:

- Header checks: `request.headers['X-Vip'] == 'true'` (key names are case-insensitive, brackets are mandatory)
- ⚠️ **`$if` cannot sit side by side with normal keys** (see the side-by-side demo in §7.4): the engine returns only the contents of `$then`,
  and sibling keys are **silently dropped without an error**
- When the condition is false and you want no fields at all, give the branch an empty object `{}`
- Fields that may be missing and are referenced in a condition must be covered by `default()` first (see §7.2b)

### 7.2b Fields that may be missing must be covered by default() (default-fallback)

Fields that **may not be sent** in a request (query parameters, optional body fields, optional headers) report
"variable undefined" when referenced directly in an expression — they do **not** fall into `$else` automatically, nor become an empty string.

```json
{"keyword": "${default(request.query.keyword, 'all')}",
 "sorted_by": "${default(request.query.sort, '') == 'price' and 'price' or ''}"}
```

**Key points**:

- Whenever the requirement says "default X when absent", "optional" or "when missing", every reference must be wrapped in `default()`
- ⚠️ **Check two things before wrapping `default()`**: ① is the field/function name spelled correctly;
  ② is the namespace written correctly (`vars.global` and `vars.interface` are two different levels).
  With a typo or the wrong level, `default()` only hides the problem, it does not fix it

### 7.1b Expressions are Python syntax (python-expressions)

Inside `${...}` and in `$if` condition values you write **Python expressions**, not JavaScript:

| Intent | Do not write | Write |
|---|---|---|
| Logical AND | `a && b` | `a and b` |
| Logical OR | `a \|\| b` | `a or b` |
| Logical NOT | `!a` | `not a` |
| Ternary | `cond ? x : y` | `x if cond else y` |

**Key points**:

- Writing `&&` reports `unexpected char '&'`; writing `? :` reports `unexpected char '?'`
- For complex branching prefer the `$if` / `$switch` directives instead of stuffing long conditions into expressions
- Comparison uses `==` `!=` `>` `<` `>=` `<=`; containment uses `in`; emptiness checks use `== None` or `default()`

### 7.5 `$repeat` (repeat)

`$repeat` can only appear as **the first element of an array**, format: `["${repeat(count or array)}", template element, ...]`.

**Fixed count**:

```json
{"items": ["${repeat(3)}", {"id": "${index}"}]}
```

**Output**:

```json
{"items":[{"id":0},{"id":1},{"id":2}]}
```

**Expression count**:

```json
{"items": ["${repeat(random_int(1, 3))}", {"id": "${index}"}]}
```

**Iterating an array** (`as` gives the element a variable name) — the request body is `{"skus": [{"name": "A"}, {"name": "B"}]}`:

```json
{"items": ["${repeat(request.body.skus, as='s')}", {"name": "${s.name}", "seq": "${index1}"}]}
```

**Output**:

```json
{"items":[{"name":"A","seq":1},{"name":"B","seq":2}]}
```

**Variables available inside the loop**: `index` starts at 0, `index1` starts at 1; also `total`, `first` (whether this is the first) and `last` (whether this is the last).

**Numeric strings**: `repeat("5")` equals `repeat(5)`. Request body numbers are often transported as strings and are converted automatically.

**Limit**: a single `$repeat` expands to at most 10000 elements; beyond that it reports `repeat_limit_exceeded`.

**Note**: `{"$repeat": 3, "template": {...}}` — this **object form is wrong**; the validator reports `repeat_misplaced`.
repeat is always written as the first array element followed by one or more template elements. Multiple elements expand in order.

### 7.6 `$switch` (switch)

The value of `$switch` must be an **array**. Each branch is `{"$if": condition, "$then": result}`, with an optional final `{"$else": result}` fallback.
The first matching branch from top to bottom is taken.

**Syntax**:

```json
{
  "$switch": [
    {"$if": "request.query.plan == 'free'", "$then": {"limit": 10}},
    {"$if": "request.query.plan == 'pro'",  "$then": {"limit": 100}},
    {"$if": "request.query.plan == 'vip'",  "$then": {"limit": 1000}},
    {"$else": {"limit": 0}}
  ]
}
```

**Input `?plan=pro`** → **Output**:

```json
{"limit": 100}
```

**Input `?plan=enterprise`** (no branch matches) → the `$else` branch: **Output**:

```json
{"limit": 0}
```

**Key points**:

- Write the expression **contents** directly in `$if` (no `${...}` wrapper), same as 7.4
- `$then` can be any JSON node (object / array / string / number)
- When no branch matches and there is **no** `$else`, the object containing `$switch` is removed entirely
- When `plan` is not sent it reports "variable undefined" and does not go to `$else`. Give a default with `default()`,
  e.g. write `default(request.query.plan, '') == 'free'` in `$if`.
- `{"$switch": "xxx", "$cases": {...}}` — this **object form is wrong**; the validator reports `switch_must_be_list`.

### 7.7 `$raw` (raw)

Use it when a template value is itself a literal of the form `${xxx}` and should not be parsed:

**Syntax**:
```json
{"desc": {"$raw": "placeholder written as ${var}"}}
```

**Output**:
```json
{"desc": "placeholder written as ${var}"}
```

Without `$raw`, `${var}` would be evaluated as an expression and might error.

### 7.8 Escaping (escape)

- A single `$` (not followed by `{`) **needs no escaping** and is output as-is.
- To output a literal `${` (without it being taken as an expression), write `$${`.

**Syntax**:
```json
{"tag": "$${var}", "price": "$100"}
```

**Output**:
```json
{"tag": "${var}", "price": "$100"}
```

### 7.9 Variables and the data bank (data-bank)

"More → Data bank" is the platform's variable and operation management center. Its usage resembles Postman's variable manager,
and it can also run database queries and API requests. The drawer has only two tabs, "Operations" and "Variables"; Variables has two
sub-tabs, "Global variables" and "Interface variables". Datasources live in "Project settings → Datasources"; AI configuration lives in
"Personal center → AI config" or "System settings → AI config", not in the data bank.

**Variables (`${vars.global.*}` / `${vars.interface.*}`)**

- **Project-level variables** (`${vars.global.variableName}`): name + value, persisted to the bank, shared across APIs, referenced directly
- Split into two kinds by "source" (the "Source" column on the page distinguishes them):
  - **Manual**: name + value, long-lived, referenceable from every request's template
  - **Captured write-back**: when a pre-/post-step runs a data bank operation, the value is extracted from the response with JSONPath (+regex) and written back
- Example: variable `env_name = staging`, template `{"env": "${vars.global.env_name}"}`
  → response `{"env": "staging"}`
- **Interface-level variables** (`${vars.interface.variableName}`): viewed/created per API in the "API variables" sub-tab
  (the API dropdown is mandatory — an interface-level variable's identity is the tuple "which API + variable name").
  When opened from an API editor via "Manage data bank", the dropdown defaults to **that API** and lists
  its interface variables immediately; from the workbench "More → Data bank" there is no API context,
  so pick an API first. It has a second source:
  capture rules in pre-/post-steps write into it (unchecked "Global" means interface level, see "Pre-/post-steps" in this section).
  Another API cannot see them
- Switching environments only changes variable values; you do not need to edit every template
- ⚠️ **Old namespaces are hard-cut with no aliases**: the old project-level name (removed 2026-10-13) and the old interface-level name
  (renamed 2026-10-14) report "variable undefined" when written into a template, and **the error text tells you what to change it to**
- **Single value limit 65535 bytes** (the value is measured in UTF-8 bytes, not characters):
  beyond that the save is rejected, with the message "the value of variable "X" is too long: N characters, M bytes,
  exceeding the 65535-byte single-value limit". One CJK character takes 3 bytes and one emoji takes 4 bytes,
  so a bit over twenty thousand CJK characters already exceeds it — you cannot estimate it by character count
- For large blobs (image base64 and the like) prefer a datasource or a file-based approach,
  and keep only a short string that references it in the variable value

**Global variables page**: the "Global variables" entry in the sidebar, below "Workbench" and above "Call logs",
gives an overview of all variables (the same data as the data bank's "Variables" tab).
Right below it, "Asset library" is the media entry point, storing images/files for response templates to reference, see §7.13.

- List fields: variable name / value / source / updated at / actions; the source is read-only and has only two values:
  **Manual** (created by a person on this page) and **auto-written** (written back during an API call,
  including the case where it overwrites a manual variable). There are exactly these two options, regardless of whether the project holds such data
- Values are masked by default; click "View" to fetch the plaintext (requires project membership, otherwise a toast), then "Hide" to mask it again
- Create/edit: variable name (required) + value + note; deletion asks for confirmation
- Public-project guests are read-only: the create/edit/delete buttons are hidden, they can look but not change
- **Search by variable name** (2026-10-10): type a name in the filter row above the table (fuzzy match — a name that contains
  this text counts), then click "Query" or press Enter in the box directly; **changing the text does not query automatically**,
  and clicking ✕ does not query automatically either — the query takes effect when you click "Query" after setting the conditions, and the list on screen always corresponds to
  the set of conditions you can see. "Reset" = clear the keyword + go back to page 1 + refetch
- **Pagination**: there is a pager below the table, **20 rows per page**, and the total is counted over the filtered result.
  Both search and pagination run **server-side** (not just filtering the page you can see), so paging does not lose items
  and the total does not lie to you
- **There is no "Refresh" button in the page header anymore** (2026-10-10): query/reset already cover "fetch again",
  and the old refresh fetched the **unfiltered** full set — click it after filtering and the filter looks broken
- **Plaintext survives paging**: a variable you revealed on page 1 is still plaintext when you go to page 2 and come back,
  with no extra click (and no extra load). Only three things take it back: edit-and-save, delete,
  and switching to another project (variable ids collide across projects)

**Datasources** (moved to "Project settings → Datasource")

- Register database connections (MySQL / PostgreSQL / SQLite / Redis, read-only; passwords are stored encrypted and never shown again)
- The "Test connection" button verifies connectivity
- **The password is typed once**: after saving it cannot be viewed or edited in place. To change it, use the "Duplicate" button.
  Duplicating clones the connection parameters into a new row, the password must be re-entered, and the old password is never copied.
- Only referenced by **database query operations**; it is the foundation of queries
- Deleting a datasource does **not** delete the operations that reference it (they are kept and marked as missing a datasource, and can be rebound)

**Operations (database query / API request)**

- **Database query**: pick a datasource + write SQL. Only SELECT is allowed, multiple statements are forbidden. There are timeouts and a row limit,
  **the row limit defaults to 1000 and the number you enter can also only go up to 1000** (query in several batches if you need more; do not expect to raise this box).
  Quotes or comments in the SQL must be closed in pairs; an unclosed one returns 400 directly (and tells you the line and column) —
  a half-written statement will not slip through "treated as a string" and run
- **API request**: sends one HTTP request, supporting GET / POST etc. It reuses the mock engine's SSRF protection (internal addresses are blocked).
- **Add variable**: the "Variable table" block in the operation edit dialog. **It is what older docs called "capture rules"**,
  the same data with the same semantics, just renamed in the UI — the capture rules you find in old docs
  are exactly the rows you add with "+ Add variable" in the dialog
  - A row is "variable name + path + optional regex", e.g. `{"var": "token", "path": "$.data.token"}`;
    when several values match, the variable is an array
  - "Regex" is for **extracting a fragment** from the value picked by the path (`"Bearer eyJ..."` → just the JWT itself);
    leave it empty to fall back to pure JSONPath, identical to before
  - **The path may be left empty**: empty means "regex only" — no JSONPath, the regex runs over the whole body;
    see "Regex only" in 7.10 for how to cut out a substring
  - But **at least one of path and regex must be filled**: both empty (or whitespace only) is rejected by the backend,
    reporting "`capture_rules[name]` must have at least one of path and regex", not quietly passing as an empty match
  - **A bad regex is caught the first time you click "Test run"**, and the red bar in the box indicates around which character
    the problem is (parentheses, brackets, quantifiers or group names), **while no data has been written yet** —
    even with "allow writes" checked. Edit safely, then click again
  - How to click a value to fill it in, how to drag-select a fragment, how to confirm a variable — see 7.10
- "Test run": executes once for real immediately, so you see the result and the captured variable values (see 7.10 for how results are shown)
- **Above the variable table is a static line of explanation** (since 2026-10-14): "unchecked = write the current API's interface-level variables
  (persisted immediately) | checked = write project-level", and it states that both are written only when **the API is really called**.
  It is **not** a dynamic annotation: the old "value of the last call · N minutes ago / ⚠ config changed" annotations were removed
  along with the capture snapshot layer (2026-10-14), and the preview no longer has any notion of "how stale this value is" —
  the preview reads the current live value from the variable table (see "Pre-steps" in this section)
- **The "Test run" in the dialog runs the unsaved draft**: you can run without saving first, and running does not persist;
  the "Test run" on a row of the data bank list runs the saved one (see 7.10)
- **There are two entries into editing an operation, both opening the same edit page**: the ✏️ in the data bank drawer's operation table,
  and the ✏️ on an operation row in pre-/post-steps. The ✏️ on a step row **only opens the edit page, not the data bank drawer**
  — you are already editing this step's config; the drawer behind it would only be one more thing to close
- **Write test runs go through the red box first**: for an operation with "allow writes" on, clicking test run first calls the row-count preview;
  with no WHERE or an estimated impact over 1 row, a red confirmation box pops up (with table name + estimated rows), and it really executes only on confirm;
  for statements the preview does not support (e.g. INSERT) the row count is shown as unknown, and it still asks before executing;
  cancel and nothing executes, nothing in the database changes
  (Note: **when the database cannot be reached** it reports a connection error, not "unknown row count" — "unknown row count" only means
  this statement cannot be counted; the two point to completely different investigations)
- **An operation with `:request.*` asks you for parameters before a test run**: when the SQL contains **any `:identifier.` form**
  (not limited to `:request.` / `:response.`; see the next item for why it is deliberately broad), clicking "Test run" first pops up a
  "request context" input box; paste a JSON payload (shape
  `{"query": {...}, "headers": {...}, "path": "...", "method": "GET"}`,
  the same shape as a mock call, and it may also carry `"body"` and `"response"`).
  **Leaving it empty still runs** — empty means no context, and the backend will name the placeholder that is missing
- **Duplicate keys in the JSON you paste are blocked**: the parser keeps only the last key of the same name, silently dropping
  the earlier values. The platform checks the raw text **before** parsing, names the key and line, and keeps your text in the
  box for editing — it will not continue with a result that lost one of your values
- The estimated row count in the red box is **computed with the parameters you gave** (the text says "preview with your parameters");
  the parameters are runtime input, are not saved onto the operation, and the next "Test run" asks again
- **Segment names may use Chinese and other non-ASCII characters** (`WHERE a = :request.query.用户ID`, as long as the JSON
  context has a key of the same name it binds). A segment name is consumed until whitespace or SQL punctuation, so a typo
  (`:request.query.用户` missing the ID, `:request.path.用户ID` with an extra segment) makes the backend report the **complete
  placeholder** with a 400, rather than truncating it and splicing the leftover half into the SQL to quietly query the wrong rows
- The rule deciding "whether to ask" is **deliberately broad**: forms the backend actually does not recognize, such as `:Vars.x` (unknown prefix),
  `:Request.query.x` (different case) and `:resp.onse.x` (typo in the segment name), trigger the prompt too.
  The cost of asking once too often is one more input box you may leave empty; asking once too rarely leaves you stuck at a 400 in the UI,
  so asking more is preferable. The backend is what really decides which placeholder is missing, so an extra ask costs nothing
  (conversely, time literals such as `12:30.00` and `a:b.c` inside comments **do not** trigger it — they are not bind placeholders)
- **Placeholder shapes inside quotes and comments do not count**: replacement only happens **outside** string literals, backtick/double-quoted identifiers
  and `-- `, `#`, `/* */` comments. So
  `WHERE note = ':request.query.foo'` queries the literal `:request.query.foo` itself
  (it is not replaced by your value, and it is not counted in the "ask or not" decision above);
  `SELECT ':request.query.id' AS 用法示例` likewise
- **An unclosed quote or comment errors out directly** (400, with line and column): something incomplete like `WHERE a = 1'; DROP ...`
  is not "treated as a string" and does not slip through — if the engine cannot know what follows, it will not run it
- **PostgreSQL dollar quoting (`$$…$$` / `$tag$…$tag$`) is not supported yet** (a known limitation, not a vulnerability):
  the semicolon in `SELECT $$a;b$$ FROM t` is treated as "multiple statements" and rejected with 400. The reason is that the keyword/semicolon check
  follows SQL lexical rules, and dollar quoting is not in our lexical model. Use ordinary single-quoted strings instead
  (`SELECT 'a;b' FROM t` works)
- **Do not put `--` directly after a placeholder**: a segment name is consumed until whitespace or punctuation,
  so `:request.query.id-- 注释` is read as the segment name `query.id--`. Add a space in between
  (`id -- 注释`) and it works
- **A wrong colon is named directly** (400, no longer an "incomprehensible database syntax error"):
  `WHERE id = :userId` that **omits the `request.` prefix** reports
  "there is an unbound colon placeholder (:userId) in the SQL". Only these prefixes are recognized:
  `:request.query/headers/body/path/method` and `:response.status/body`.
  If that colon was meant as plain text, wrap it in single quotes (`WHERE note = ':userId'`) —
  colons inside quotes do not participate in this check
- The "request context" input box is short (about 52px high, scrollable inside): that is the dialog component's fixed height,
  pasting JSON is unaffected; the expected JSON shape is also printed in the dialog body, so you do not have to drag the box around
- Only database query operations ask for context; API request (HTTP) operations run directly without asking
- Parameterized operations go through the same gate in the drawer's "Test run" and in the pre-/post-step "Test run this step",
  both entries ask for parameters first and then pass the red box (the same input box)

**Variables in operation inputs (`${vars.global.*}` / `${vars.interface.*}`)**

- **Data bank operations support the same two levels**: the whole SQL statement, the HTTP URL, header values, the raw body,
  and the value of **enabled text rows** in urlencoded / form-data are resolved before a test run / execution;
  header names, file rows and disabled rows are left untouched.
- **SQL variables are only parameter-bound**: before the statement reaches the database, each reference is replaced with a
  driver placeholder and its value is passed as a bind parameter, **never spliced into the SQL text**. A reference must therefore
  sit in SQL code position: inside a string literal or comment, saving, test runs and row-count previews all return 400;
  an object/array value also returns 400 (it cannot be bound), as do missing values and invalid expressions.
- **Values are bound exactly as the database stores them, with no guessing type conversion**: on PostgreSQL, binding a
  string to a numeric column requires the user to cast explicitly, for example `${vars.global.id}::int`; without the
  cast the database reports a type error instead of converting it automatically.
- `$${...}` is the literal escape: the first `$` is dropped and the rest is emitted as literal text (bound as a literal value in SQL);
  the inner expression is not resolved.
- **A draft test run or row-count preview needs `api_id` to resolve `${vars.interface.*}`**: opening the operation from the API
  editor's "Manage data bank" or from a step row supplies it automatically; opening the data bank from the workbench's
  "More → Data bank" has no API context. Without `api_id` the call returns 400 and tells you to use `${vars.global.*}`
  or open the operation from the API editor.
- These inputs resolve only `${vars.global.*}` / `${vars.interface.*}`; any other `${...}` returns 400 as an unresolvable
  variable reference and is never sent as-is (response headers follow a different rule — known items render, everything else
  passes through as-is; see §6.2).
- An HTTP raw body is rebuilt structurally only when a **real** variable reference is present; a body with no reference is sent
  byte-for-byte unchanged (spacing, key order and serialization form are preserved).

### 7.9b Referencing upstream responses (upstream-response)

API A's response is randomly generated (`uuid_short()`, `random_int()`), and API B needs to decide based on
"the one A the user actually called". Every time A **renders successfully**, its response is kept per project + session
for 30 minutes, and B references it directly through the `upstream` namespace.

**Upstream references in HTML / XML / text bodies**: when the response format is
HTML, XML or text, the body may contain **exactly one** upstream expression and must
bind the upstream API at the same time:
`${default(upstream.api[__step_output__:<step ID>:/id].body.<field>, '访客')}`.
During planning and approval `<step ID>` points at the step that creates upstream
API A; on execution only that one place is replaced with the real API id, and
**the rest of the body is preserved verbatim** (it is not rewritten into a JSON
template). The fallback literal is fixed to `'访客'`. A second `${...}` or a
different fallback value is rejected. Without an upstream binding that one
expression is not replaced (it stays literal after saving) and every call fails
with an expression syntax error, so always bind the upstream API.

**The editor preview is a reader too**: the response template's live preview, variable hover hints and the function
library's "Test run" all read **the most recent successful snapshot in the project** with the "no session" semantics
(the same project visibility check as the variable table still applies). So once A has been called, B's template preview should no longer report
"variable undefined". If several sessions in the project have each called A, the preview may pick one that is not the
one you want — to reproduce a specific session exactly, use a real call with the same `X-Mock-Session`. ⚠️ The data
bank SQL "Test run" is not included: it still has no upstream context (see below).

- ⚠️ **Missing means fall back**: if A was never called, it is older than 30 minutes, or it carries another session, the reference is
  a chainable Undefined (no 500); you must provide a fallback with
  `${default(upstream.api[12].body.x, 'fallback')}` or
  `${upstream.api[12].body.x | default('fallback')}`, and
  `${upstream.api[12] is defined}` is `false`; rendering without a fallback reports "variable undefined"
- The conditions of `$if` / `$switch` are **bare expressions** (do not wrap them in `${}`); when a condition references a possibly missing
  field it must likewise be wrapped in `default()`, otherwise condition evaluation errors and `$else` is never reached

**Template references** (usable in `${...}` expressions, `$if` / `$switch` conditions and `$set`):

| Syntax | Meaning |
|---|---|
| `${upstream.api[12].body.order_id}` | The body field of API 12's most recent successful response |
| `${upstream.api.12.body.order_id}` | Dotted form, equivalent to the bracket form |
| `${upstream.example[9].body.order_id}` | The most recent successful response of template (example) 9 |
| `${upstream.api[12].status}` | The **HTTP status code** of that response, not the `status` field in the body |
| `${upstream.api[12].example_id}` | Which example this snapshot came from |
| `${upstream.api[12].snapshot_id}` | Snapshot id, for troubleshooting |

- `body` is the **parsed object** when the response body is JSON, and you can read subfields further; when it is not JSON it is
  the **truncated text** (truncation rule: 32KB below)
- Only **literal numeric ids** are recognized: `upstream.api[12]` works, `upstream.api[some_var]` does not
  — dynamic ids cannot be loaded before rendering, so they are treated as missing
- It can be referenced in header templates too, with the same scan rule as the body. ⚠️ A failed header render follows §6.2's
  "original-text fallback": when the upstream is missing and no `default()` is written, that header sends the `${...}` text
  to the client as-is (no error), so always cover upstream references in headers with `default()`
- When missing, the "variable undefined" message names `upstream.api[12].xxx`, which is the same kind of error as
  referencing a misspelled variable — so wherever you use `upstream.`, first think "has A definitely been called?"

**Sessions (X-Mock-Session)**

- Header `X-Mock-Session`, valid value is 1–64 characters, only `[A-Za-z0-9._:-]` allowed;
  the header name is **case-insensitive**, the **value is case-sensitive** (`ABC` and `abc` are two different sessions,
  compared byte-wise in the database)
- Provided: A's snapshots are isolated by that session; B reads only **this session's** snapshots, strictly isolated with no fallback
- Not provided: A's snapshots are recorded under "no session"; B without one reads **the most recent one in the project** (which may cross sessions),
  for "estimate the most recent A"
- An invalid value (too long, contains spaces etc.) **is treated as not provided** and logs a warning; it will not turn the mock into a 400
- The session key **is not authentication**: it only correlates; it is **not echoed** in response headers or call logs
- ⚠️ When A and B are called **in parallel**, B may not see A — this is a call-order issue: B reads
  "the snapshot already persisted at this moment", and A has not returned yet, so there is none. For a stable reproduction, call A first, then B

**What is stored, and for how long**

- Only responses where **rendering succeeded and both pre- and post-steps succeeded** are recorded; if any step failed, what is stored is the error body,
  not A's real data, so it is not recorded
- The response body is truncated at **32KB** of UTF-8; the truncated content is stored as-is, so the JSON may become unparsable.
  ⚠️ Truncation means **fields further back become "missing"**: when A's response exceeds 32KB, a field past
  the 32KB mark that B references yields the fallback value (no error). If you need fields from a large response,
  make A return only the necessary fields, or put the large fields into an asset/datasource
- TTL **30 minutes**: reads only see snapshots within 30 minutes; expired rows are cleaned per project on a throttle
- **Asset responses are not recorded**: their body is only an `asset:<id>` reference with no business fields
- Repeated calls with the same **(session, API, template)** overwrite the old snapshot ("most recent" semantics);
  when the same API hits **different templates**, each keeps a row (an API reference takes the newest of them),
  so it does not grow without bound; each project keeps at most 5000 rows, and the oldest are evicted beyond that. Cleanup runs in batches
  within a budget of about 120ms (once every 60s, about 8k rows per 120ms), and if a large backlog remains it continues
  in the next minute. When sustained writes exceed cleanup capacity (above about 130 requests/second) the row count temporarily exceeds
  the limit and is pressed back down after the rate drops
- References are scanned once **when the template/operation is saved** and persisted; at runtime they are read directly (no per-request scan)
- If a template has too many unclosed `${` and the scan cannot finish within budget, saving returns 400 with
  "the template contains too many unclosed ${ placeholders", and no partial references are written; fix the template first
- The save side has size limits: template body ≤ 1MB, step SQL ≤ 256KB, serialized response headers ≤ 256KB
  (over the limit on create returns 422; on update returns 400). Existing rows already over the limit (historical data
  or produced by import) can still have their name/match conditions saved as long as the body/headers are unchanged; once the body or headers are modified
  and remain over the limit after the modification (even if made smaller), the save is still rejected
- A full-form save of an existing template will not fail because "the old large body was sent back unchanged": the backend only applies the limit to
  bodies/headers that **differ from the old row and are still over the limit after the change**, so renaming alone cannot be blocked
- A single request loads at most **64 distinct references** (to stop a template referencing thousands of ids from inflating every request
  to tens of MB); the excess is treated as missing (Undefined, coverable with `default()`).
  References are **fully scanned** when the template is saved (not truncated at 1MB); existing rows from before 0054 also do a full
  fallback scan on their first real call
- Recording is best-effort: a failed snapshot write only logs a warning and **does not affect** A's response

**Binding in pre-step SQL** (the `:upstream.` prefix):

```sql
SELECT * FROM orders WHERE id = :upstream.api.12.body.order_id
SELECT * FROM orders WHERE status = :upstream.api.12.status
SELECT * FROM t WHERE x = :upstream.example.9.body.some_field
```

- References in step SQL are scanned at save time (not truncated); existing rows from before 0054 do a
  fallback scan on their first real call and write it back
- A missing reference, or a value that is not scalar (object/array) → **that step fails and names the complete placeholder**,
  rather than handing half a value to the driver and getting an incomprehensible syntax error; the message gives two ways out:
  call the upstream API first, or configure `required: false` + `fallback` as in the next line
- ⚠️ **On a real call the client sees 500 + `pre_steps_failed`** (the same sanitized exit as other pre-step failures):
  which placeholder exactly, and why it failed, are in the **call log's step details/detail**;
  **only the data bank "Test run" reports the 400 with the name directly** (a test run has no upstream context)
- If you do not want a hard dependency on this step: configure `"required": false` + `"fallback"`,
  and continue with the fallback variable when it is missing (semantics identical to other optional steps, see "Pre-/post-steps" in §7.9)
- **The data bank "Test run" has no upstream context**: SQL containing `:upstream.` during a test run
  returns an explicit 400 with the message "upstream responses can only be bound on a real mock call; a data bank test run has no
  upstream context"

**How to confirm which A that B used**

- Successful response header: `X-Mock-Upstream: api:12#5,example:9#5` (`kind:id#snapshot_id`,
  present only when a snapshot was really loaded this time). The Try It drawer shows it
- Call log detail: `upstream_refs`, shaped like
  `[{"kind": "api", "id": 12, "snapshot_id": 5, "at": "..."}]` (without the session key)

**Full example: A randomly produces an order, B branches on A's status**

A (API id=12)'s response template:

```json
{
  "order_id": "${uuid_short()}",
  "pay_status": "${random_choice(['paid', 'unpaid'])}",
  "amount": "${random_int(10, 99)}"
}
```

B (API id=13)'s response template: call A first, then B, with **the same** `X-Mock-Session`
on both requests (e.g. `s-1`), and only then does B see **this** A:

```json
{
  "$if": "default(upstream.api[12].body.pay_status, '') == 'paid'",
  "$then": {
    "code": 0,
    "order_id": "${upstream.api[12].body.order_id}",
    "upstream_http_status": "${upstream.api[12].status}",
    "paid": true
  },
  "$else": {
    "code": 404,
    "order_id": "${default(upstream.api[12].body.order_id, '')}",
    "paid": false
  }
}
```

- A never called, or older than 30 minutes: B takes `$else` (`default()` turns the missing value into `''`),
  and does not report "variable undefined"
- A called and `pay_status=paid`: B gets the `order_id` of **the same** A — A is random every time,
  which is exactly the solution to "cannot get the A the user actually called"
- Note `upstream.api[12].status` is the **HTTP status code** of that A response (200 here),
  not the `pay_status` in the body

**Security notes**

- `X-Mock-Session` is a **correlation identifier**, not authentication: anyone with the same value can read that set of snapshots,
  so do not use it as access control
- Snapshots are isolated **per project**: cross-project references do not work; `upstream` only looks within the current project
- Do not put real secrets in mock responses: snapshots store the response body verbatim for 30 minutes,
  and project members can create their own API to reference it (call logs only record "which snapshot was referenced",
  do not store the body, and do not echo the session value)

### 7.10 Preview pane (line numbers + folding) (preview-pane)

Everywhere you "look at a body" the shape is the same: a dark code box, line numbers on the left, a fold triangle to the left of container nodes.
The response template's live preview, the pre-/post-step preview, data bank test-run results, function library run results,
the request/response Body and raw JSON of call logs, version history bodies, before/after values in the audit log,
and the AI assistant's thinking and drafts all look like this.

- **Line numbers re-flow automatically**: fold a few lines away and the numbers below move up; no manual counting
- **Click a triangle to fold/unfold level by level**, or click the inline `{...}` / `[...]` / `<tag>...</tag>` to expand
- **Format is auto-detected**: JSON, XML and HTML fold into trees; everything else is shown line by line as plain text, and **plain text gets line numbers too**
- **Expansion depth is chosen automatically**: with many nodes only the first two levels expand by default, so one screen does not get thousands of lines
- **Oversized content is not force-expanded**: when the body exceeds 1MB or plain text exceeds 5000 lines the raw text is shown,
  with "raw text only" stated at the top; above 200KB only the first 200KB is shown, annotated below with "response body too long, the preview shows only the first 200KB"
- **When the body is truncated, drag-to-derive is off** (the truncation point is 200KB): the bottom hint bar says
  "body truncated, drag-to-derive disabled". Regex-only is **disabled as well** in this case: what you select is the sliced
  view, but the regex matches the whole body the backend holds, so the positions do not line up at all and it is better not to offer it;
  clicking a value still works, it just degrades to **whole-value** fill (one click writes the whole value into the variable row, no regex derivation)
- **A warning when a value is too long**: when the value containing the selection exceeds 8000 characters, or the derived regex exceeds 8000
  characters, the derivation result is annotated directly with "exceeds the backend regex capture limit" — the save would be rejected anyway,
  so it is better to say so on the spot
- **The regex derived from drag-selection has two modes, switchable below the derivation result**:
  - **Tolerant** (default): wraps **a run of consecutive characters of the same class** into a capture group, matched by a character class.
    Suited to content that changes every time (JWTs, timestamps) — it still matches when the content changes.
    The side effect: for data written without separators (e.g. `AV123IBV123I`) you get **the whole run**,
    because "the entire run of the same class" is exactly the whole string; that is not a bug.
  - **Exact**: locks **the selected text character by character** inside the group. Suited to fixed values (usernames, fixed IDs),
    and the **only way out** for unseparated data: selecting `AV123` inside `AV123IBV123I`
    and switching to exact yields `^(AV123)IBV123I$`, matching `AV123` in exactly one place.
  - After switching you **must click "Test" again** — what you got is a new regex that has never been tested.
- **Selecting only part of it is fine**: consecutive characters of the same class get wrapped in together. Selecting
  `iewer1` inside `viewer1` in tolerant mode gives `viewer1` (the leading `v` comes along), not `iewer1`.
  If there are other characters before or after (`Bearer ` in `Bearer eyJ...`), they become **anchors** in the regex,
  guaranteeing exactly one match within a value.
- **The derived regex is verified on the spot; if it cannot cut out your selection it is not offered** (the note explains why).
  This prevents "over-capture" — selecting `abc123` inside `user-abc123`, the old rule gave you `user`,
  the new rule gives `abc123`. On a wrong cut no rule is produced, rather than a quietly wrong one.
- **After changing the path or regex, that test conclusion is void**: the note turns amber with
  "path or regex changed, test again". The green "1 match" from the previous round only vouches for **that**
  regex of the previous round, not for the current one you have never tested.
- **If the pattern contains a literal that does not exist in the data, it silently matches nothing** (e.g. a stray `¡` typed into the regex):
  the variable stays `null` **without an error**. Clicking "Test" names that literal in the conclusion
  ("the "¡" in the pattern does not exist in the data"). Not erroring at runtime is deliberate —
  "no value this round" and "the rule is wrong" are two different things and should not be conflated during capture;
  the test channel is where you find out about typos.
- **A bad JSONPath is blocked at save time**: filter expressions such as `$.rows[?(@.k=="av")].t` are
  **not supported**; saving/editing/test-running such an operation reports "invalid JSONPath" (the same parser as at runtime,
  so anything that passes at save time will definitely run). To "take only the Nth row", hard-code the index (`$.rows[0].t`).
  ⚠️ **Old data saved before this validation** may still carry an invalid path: it is caught **at runtime**,
  and the runtime interception **is subject to the capture budget** (see the next item) — when the budget runs out it does not error but
  returns `null` as "no match".
- **Capture has a request-level time budget (default 4 seconds)**: all capture rules in one request share a
  4-second window (tunable via `SIMMOCK_REGEX_REQUEST_BUDGET_S`). When there are many rules or big results,
  after the budget runs out **the remaining rules are not evaluated** (no error): if no earlier rule captured these variables
  the value is `null`; if **an earlier rule with the same name already captured a value**, that value is kept
  (the short-circuit does not overwrite it with `null`). The server logs a throttled line
  (`capture budget exhausted: N rules treated as no match (None)`).
  This is a deliberate trade-off: **rather give fewer values than let one request get arbitrarily slow** — expensive validation (JSONPath parsing,
  regex compilation) all sits behind the short-circuit, so wall-clock stays pinned to the budget.
  **How to tell budget exhaustion from a genuine non-capture**: the `/run` and `/preview` response bodies carry
  `capture_skipped` (the number of rules short-circuited this time, 0 means it did not happen); the capture summary below the "Run" panel and in the operation dialog
  also says "N rules were treated as no match because the request budget ran out this time".
  So "the same invalid rule sometimes reports 400 and sometimes silently returns `null`" is expected: **when there is budget left**
  the validation step is reached. If you see a field full of `null`s, investigate with the following first:
  ① too many rules (the per-operation limit is 200) → split into several operations;
  ② the regex itself is slow → use an equivalent non-backtracking form.
  Do not confuse this with a **different** limit: when the capture **result set** exceeds 2MB it is a **straight 400**
  ("capture result too large, this request failed") and produces no `null`; in that case add `LIMIT` to the SQL
  or select only the columns you need.
- **The box is at most 320px tall**: overflow scrolls inside the box and does not stretch the page (the response preview used to have no height limit,
  and a long template pushed the editor page very tall)

**The code card in the operation edit dialog**: under Data bank → Operations → create/edit dialog, SQL uses a dark code box,
while an API request is **one card + three tabs** (Params / Headers / Body). The left of the card header is the tab strip and the
right is a row of ✎Format / ⧉Copy / ⛶Zoom (only one copy, following the current tab); the middle is the current tab's
editor, and test-run results land in **this card's own preview area**, not in a separate dialog. The debug loop described in the next few
paragraphs lives in this dialog.

- **The API request URL is a single-line input**, and query-string key/values are edited in the Params tab (see below)
- Params / Headers / Body share the SQL "Zoom edit" dialog (⛶), with content synced live with the card
- The API request's ▶ and ✦ are **shared by the three tabs** (placed on the "Method" row), so they can be clicked only once
- **The live preview is pulled out of the Body tab and stays in the card**: switching to Params or Headers still shows the result
  just produced (previously the preview hung off the Body card, so editing Headers hid it)
- The tab strip supports the keyboard: ←/→ switch, Home/End jump to the ends, and the focus ring is visible
- There is a **blue dot** next to the Body tab label meaning "a body is set", so a glance tells you which request carries a body
- The preview area is collapsible and the collapsed state is remembered per project (still collapsed next time); clicking the collapse bar expands it, and ▶ and ✦
  always stay in the card header, clickable whether collapsed or not
- Visitors of a public project **cannot see the data bank entry** (the "More" menu and "Manage data bank" in pre-/post-steps
  are hidden from visitors), so they cannot open this dialog; if they do reach it read-only, ▶ and ✦ are gray too.
  The backend is tightened the same way: creating, updating and deleting datasources are open only to the project owner or a project administrator,
  while operations and variables are open to project members (viewers can read, not write),
  and public-project visitors get a straight 403.

**Params tab (query-string key/value pairs)**: the query string in the URL is parsed into Key/Value rows, **synced both ways** with the URL
— edit the table and the URL changes immediately; edit the URL and it is parsed back into the table immediately.

- The checkbox in front of each row: **an unchecked row does not appear in the URL** but stays in the table. Change a value and check it back,
  no retyping needed (this is exactly why it is a two-way merge instead of a plain replace)
- **Multiple values for the same key are preserved** (`?tag=a&tag=b` is two rows, not one). The old dictionary-based design silently
  swallowed the latter; this "same name, send only one" loss cannot happen here
- Spaces and other characters in Key or Value are encoded automatically when written back to the URL; rows with an empty Key are skipped
  (`?=value` is meaningless)

**Five Body formats**: the top of the Body tab is a row of format radios; pick one and the editor switches to it.

| Format | Editor | What is sent |
|---|---|---|
| `none` | None (just a note) | No body |
| `x-www-form-urlencoded` | Key/Value table | `a=1&b=2`, Content-Type written by the executor |
| `raw` | Text box, subtype JSON / Text / XML | The raw string; Content-Type filled from the subtype when missing |
| `form-data` | Key/Value table, each row optionally "text / file" | multipart, boundary generated by the executor |
| `binary` | Pick a file from the **asset library** | The whole file's bytes, Content-Type from the sniffed mime |

- **Content-Type is written into Headers automatically by the format selector**: choosing raw·JSON adds
  `application/json`, choosing urlencoded adds `application/x-www-form-urlencoded`.
  If you wrote another value by hand, yours wins (it is only filled when missing). When the Headers block is not valid JSON
  **your text is left alone**, and only a yellow hint appears on the format row — overwriting half of your JSON is much worse than not syncing.
  **Duplicate keys in the same object**, however, block saving and test runs and are named explicitly (the parser keeps only
  the last value; earlier ones have no effect) — remove the duplicates to continue
- **form-data and binary Content-Type are not written by the frontend**: the multipart boundary and the binary
  mime are decided by the executor (any value the frontend writes would be doing the executor's job, and could override the boundary httpx
  brings itself, leaving the server with an unparsable request)
- **File fields can only pick "upload" assets from the asset library**: external-link assets do not store file content, so picking one contributes
  nothing to the request body; the picker rejects it on the spot and explains why
- **raw body limit 64KB** (the database column is TEXT). To send a larger file use `binary` with the asset library
  (single file ≤11MB, consistent with the asset library's upload limit)
- GET / HEAD never send a body; even with form-data configured, an empty multipart is not sent

**Draft test runs (run without saving)**:

- ▶ test run executes **the current form's content**; you can run without saving, and even without a name (the name only goes into the log)
- **Nothing is persisted after a test**: trying repeatedly and editing the SQL does not add rows to the operation list;
  only clicking "Save" really creates/updates
- The result goes straight into this card's preview area; on error (syntax error, gate rejection, unreachable database) **the preview area** shows a red
  error bar, and **the previous result is cleared** (deliberate: that result belongs to the old SQL, and keeping it would be taken as just produced). The variable table is **untouched** —
  the variable rows and regexes you configured are still there
- This red bar is **in the preview area** (below the row with the "Failed" label) and is **not the same place** as the ✎ format red bar:
  the format red bar is **directly below the editor** (when brackets/quotes are unclosed) and says "why"
  formatting failed; a test-run error says "this run did not succeed". They do not overwrite each other and each stays until the next
  corresponding action, so you may occasionally see both at once — they are about two different things
- With the draft's "allow writes" on, clicking ▶ is **two hops**: the first hop only counts rows without executing, popping the red box;
  only after confirmation does it really run with a ticket. The ticket binds the SQL digest and the execution context (datasource + bind parameters + write flag),
  expires in 10 minutes and is single-use, so "the row count you saw in the red box" is "the row count that will execute",
  and double-clicking ▶ still writes only once
- Statements whose row count cannot be computed (INSERT, multi-table UPDATE) show "unknown" in the red box, and still confirm before executing

**Click a value to fill it in (clicking a value in the result fills the path into the variable row)**:

- In the result preview **move the mouse over any value** and a dashed underline appears under it, with the full path in the bottom hint bar;
  click once to write that path into the **active row** of the variable table
- The variable name is only suggested from the path's last segment when the name is **empty** (`$.rows[0].user_id` → `user_id`),
  and an existing name is never overwritten
- With no active row (just opened, or no variable rows at all), clicking a value **creates a new row automatically** and then fills it
- The API request preview only shows the response body, so the path gets **a `$.body` prefix automatically**
  (writing `$.data.token` from the body into the variable row gives `$.body.data.token`) — no hand-writing
- Things it cannot grab must be written by hand: for a plain-text body, click any line, write the path `$.body` and write the regex yourself.
  Note that a plain-text path is **always `$.body`** — clicking line 3 still gives you **the whole body**,
  not that line; to cut out a fragment use drag-selection (next paragraph) or write the regex yourself
- XML/HTML and "raw text only" bodies do not support fill-by-value, and the bottom explains why

**All four node kinds are clickable (each gives you a usable path)**:

- There are **four kinds of things to click** in the result preview: leaf values, **key names**, **containers** (arrays or objects),
  and **the root of the whole JSON**
- Clicking a **key name** and clicking its value give **the same** path — JSONPath addresses the value, not the key itself.
  A key name is often much easier to click than a value (short, no escapes), so it is clickable too
- Clicking a **container** gives **the container's own path**: clicking the key name `rows`, or the `[` below it,
  both give `$.rows` (clicking an object means clicking its `{`). Clicking the `{...}` summary while collapsed does not work —
  that is the expand control, not a value target
- Clicking the **root** (the outermost `{`) gives `$`, i.e. the whole result itself
- Empty containers `{}` / `[]` also count as clickable values — it is that empty array or empty object
- One place gives no path: the inline "`{...} // deeper content truncated`" summary. That segment is a render placeholder, not a real value,
  so clicking it retrieves nothing, which is why it deliberately yields no path

**Drag-select a substring (select a range and the regex is derived for you)**:

- **Drag-select a range on a string value** and the derivation result appears at the bottom: path / selected text / prefix / derived regex,
  plus two buttons — "**Apply**" writes it into the variable row, "**Use whole value**" drops the regex and fills the whole value
- **The derivation result is not written automatically**; only clicking "Apply" writes it. When the same text appears several times in the result the prefix may be guessed wrong,
  so what you get is a preview, not a conclusion
- The regex shape: `prefix(character class)`. The prefix is generated from "the preceding segment + the position you selected";
  the selected part is grouped into a character class by alphanumerics / tokens containing `-` `.` `=`, and the rest is escaped literally
- **Selecting the whole value equals not cutting anything**: the whole value is exactly JSONPath semantics, and adding a regex only complicates the rule without changing behavior,
  so use the "Use whole value" path then
- Only string values support drag-selection; numbers/booleans/null need one click, no substring cutting
- **Consecutive whitespace in the prefix collapses into `\s+`**: tokens and timestamps change every request,
  and hard-coding the whitespace literally would fail next time (the cost is ambiguity when the same whitespace repeats in one segment,
  which is why we ask you to take a look first)
- **This section's limits only apply to rows with a path filled in**: cross-value selection, cross-line selection and non-string values
  get no regex, and the bottom explains why. The reason is that once you cross out of that value, the prefix no longer matches what it should match.
  Rows with "regex only" do not have this limit, see below

**Regex only (empty path, the regex runs on the whole body)**:

- Empty path with a non-empty regex means "regex only". There is **no path** then; the regex runs on **the text you see in the preview**
  — WYSIWYG: the characters you selected in the preview are exactly the characters the regex will match
- That text is **zero-indentation** canonical JSON (one item per line, indentation always empty). So the quotes, colons and spaces after keys are
  all in there, and you do not have to worry about a single character
- **The selection range is unlimited**: you can cross values, cross lines, and cross into other objects. As long as it is a segment of that text,
  a regex can be derived for you
- The only case where it cannot derive is **when the selection crosses a collapsed node** — you did not see that text, so it is not inside the range you selected.
  The bottom explains this; expand the node first and then select
- The derivation result is still marked "**guessed**", because the machine cannot tell "the same text also appears elsewhere".
  So "Apply" **starts disabled and you must click "Test" first**: the test runs on **the same** text
  and tells you how many matches there are; only after a match does "Apply" become clickable
- A test with 0 matches is 0 matches, not "the regex is wrong" — change the selection range, or write the regex by hand in the variable row
- **The "selected value 8000 characters" limit does not apply to regex only** (the body may be long, and applying the value limit
  to a regex that runs over the whole body is meaningless). The regex's **own** length limit still applies
- When the body exceeds 200KB and is truncated, **drag-derivation is disabled**; the reason is in the truncation item above

**The active row (which row a click fills)**:

- Both click-to-fill and drag-select "Apply" write into the **active row** — the row with a ▶ badge at the start and a blue border and background
- **A new row created by "+ Add variable" becomes the active row automatically**
- **Opening an operation that already has variables has no active row**. Clicking a value then **creates a new row** instead of overwriting
  row 1 you configured earlier — just delete the new row, whereas an overwrite cannot be undone. To edit a specific row directly, click it first
- Switching the active row is **either way**: **click anywhere in the row**, or Tab to focus the row and press **the up/down arrow keys**
  (up/down inside an input still moves the cursor and is not hijacked)
- **It does not jump to the next row automatically after filling** — people who only want to change one row do not want to be carried away; when filling several in a row the arrow keys are faster
- Variable name rule: a **bare name** (no dots) is the variable name itself; which layer it goes into is decided by the row's "Global"
  checkbox (unchecked = interface level `${vars.interface.*}`, checked = project level `${vars.global.*}`),
  see "Capture rule scope" in this section
- **The "Regex" column is not shown by default**: click "+ Regex" at the row end to expand the input. Rows whose path is `$.body`
  expand it directly (the most common use for a plain-text body is exactly cutting a substring)
- "Test" on a variable row evaluates in place using **this test run's result** as the sample (see below)

**"Test" on a variable row (in-place evaluation)**:

- The sample comes automatically from **this dialog's test-run result**, with no manual JSON pasting; without a test run the button is gray,
  hinting "please test run first: the sample for evaluation comes from the test-run result"
- The result appears **below that row**: green "1 match" / amber "N matches" / gray "no match",
  and red "evaluation failed" + an explanation on error (invalid regex, nested quantifiers, the captured value is not a string and so on
  are all named clearly). On a match a value tree is attached; click "Collapse" to fold it back
- The panel also shows the path and regex used this time, so you can check "which one was tested"
- **A new sample voids the old conclusion**: clicking ▶ test run again clears the test conclusions of all rows on the spot —
  "1 match" is a judgment about the previous result, and keeping it would make people think the rule has been verified
- When the result serializes to over 1 million characters it cannot be used as a sample. **Database queries** suggest lowering the "row limit" and retrying;
  **API requests have no row-limit control** (that item only shows for database queries), so with an oversized body you can only
  use a narrower regex range (make the path grab less) or split this call into several
- **Regex-only rows do not count against this 1MB**: they run in place on the preview text without serializing the result into a sample.
  But when the body has been truncated (over 200KB) they refuse to test and explain why — match counts reported on a truncated view are not trustworthy
- When the body is not JSON, regex-only rules cannot be tested and the message tells you to use JSONPath instead

**SQL formatting (✎)**:

- The ✎ in the SQL card header: **uppercase keywords + indent by bracket level**. Pure frontend text transformation, no backend call
- **Text inside strings and comments is untouched**: the select in `'it''s a select'` and `-- select 1` is not uppercased
- **When brackets/quotes/block comments are unclosed, not a single character changes**; only a red hint appears below the editor
  (when the structure is broken, any reflow may turn the SQL into a different statement)
- Headers and Body each have their own ✎: Headers go through JSON beautification, and **the button is gray when Headers is not valid JSON**;
  **the button is gray when Body is not valid JSON**
  (form encoding, plain text and JWT strings should be sent as-is anyway)
- Formatting does not promise "your SQL looks better"; it only uppercases and indents

**Side effects of deleting an operation**:

- Deleting an operation **deletes all AI sessions and messages under it**. This is a cascading cleanup with
  **no restore entry** (the operation's AI conversations and messages are deleted too and disappear from history)
- **Which layer does the cleaning**: message cleanup is split between two mechanisms, and either one alone is enough —
  databases created by migrations have an `ON DELETE CASCADE` foreign key, so the database takes the messages with it;
  databases created from `simmock_schema.sql` **have no foreign key constraints** (the script says so on its line 4),
  and rely on the application layer explicitly clearing the session **and its messages** in the same delete.
  Without that layer, messages in such databases would linger forever (the session is gone but the messages remain, piling up),
  so "AI history disappears with it" holds on both kinds of database, but **not through the same mechanism**
- Only sessions **hanging off this operation** are deleted. History whose `op_id` is empty (records older than this change)
  and its messages are unaffected
- **Pre-/post-steps stop working**: steps that reference it show "Deleted" and editing is disabled
- The delete entry is at the end of the row in the data bank drawer's operation list; the confirmation box says "pre-steps referencing it will stop working"
  and does **not** mention AI history — you have to remember that yourself

**Pre-steps**: configured on the "Pre-steps" tab of the response template editor.

- Templates under the same API no longer each carry their own pre-steps; the API-level config is read for all of them
- Pre-steps carried by old templates keep working; when the API level is empty the template level is used as a fallback and a warning is logged
- Attach 1..10 data bank operations to an API; once a template is hit they **execute in order**
- Variables captured by the operations are layered by the capture rule's `scope`: unchecked "Global" goes to **interface level**
  `${vars.interface.variableName}` (default), checked goes to **project level** `${vars.global.variableName}`
- Typical scenario: when a request arrives, query the database for the latest config/dictionary values, then render them into the response:

```json
{
  "user_id": "${vars.global.ok}",
  "greeting": "${vars.global.greeting}"
}
```

- When a pre-step fails the request returns 500 `pre_steps_failed`, and the reason is written to the call log
- **The live preview reads the real values in the variable table** (since 2026-10-14)

  Previously the live preview did not run pre-steps, so `${vars.global.*}` in the preview context was always empty — for a pre-step
  that had long been called, writing `${vars.global.latest_user_id}` in the editor still reported "variable undefined",
  and you had to click "Try It → Test send" every time to see what it looked like. Now the preview reads values from the variable table by **the names referenced in the template**:
  project-level reads project-level rows, interface-level reads **this API's** rows — **the same table and the same lookup rules** as a real run,
  so **what the preview shows is the real value in the variable table** (consistent with what the "Data bank → Variables"
  page shows; sensitive variables are real values too, the preview no longer masks them).

  The preview **still does not run pre-/post-steps**, nor execute any operation: it only reads values **already written into the variable table**.
  So the ways to give the preview values are:

  | What you want the preview to show | How to give it a value |
  |---|---|
  | Project-level `${vars.global.variableName}` | Create it manually under "Data bank → Variables"; or check "Global" on the capture rule and **really run** the API once; or click "Write variable" in the operation dialog |
  | Interface-level `${vars.interface.variableName}` | **Really run** this API's pre-/post-steps once (unchecked "Global" on the capture rule means interface level); or click "Write variable" in the operation dialog |

  ⚠️ The ▶ "Test run" in the operation dialog **does not write the variable table** (it only previews, never persists). To write once immediately,
  use "Write variable" next to it — only **saved** operations have this button.

- **Two kinds of error when a variable cannot be resolved** (the same texts in preview and real runs, split by cause):

  | Message | Meaning | What to do |
  |---|---|---|
  | "variable undefined: vars.global.xxx. The live preview does not run pre-steps, so a value exists only after "Try It → Test send"" | The variable table has **not a single row** in this namespace | Go run "Try It → Test send" once, or create the variable first |
  | "variable undefined: there is no variable named "X" in vars.global — the variable name may be misspelled, or the capture rule did not match" | The variable table **has other variables**, just not this name | Check the variable name / capture rule |

  The old namespaces (old project-level name / old interface-level name) report a third kind: "removed, unified as…" / "renamed to…",
  and give the corrected form directly.
- The step executor crashing itself (datasource driver bug, database throwing an unexpected exception) is also counted as this step:
  it likewise returns 500 `pre_steps_failed`, only with `code` being `internal_error`,
  meaning "this is not a bad operation config, the executor blew up"; the exception text only goes to the server log
- **Single-step test run**: the ▷ on a step row runs only that step (for real), and the result is shown in the preview area below it per step;
  re-running the same step overwrites the old result while the other steps' results stay for comparison; see §7.10 for the presentation
  (write operations also go through the red box first, see 7.9)
- **The ✏️ on a step row goes straight to this data bank operation's edit page** (the same edit page, the drawer does not open),
  and saving brings you back to the step row; the step itself needs no reconfiguration; when the operation has been deleted the row shows "Deleted" and ✏️ is disabled

**Post-steps**: configured on the "Post-steps" tab of the same editor, attached to the whole API.

- Attach 1..10 data bank operations to an API; they **execute in order** after the response renders successfully
- The inputs are the rendered response's status code and body; when the body exceeds 4KB only the truncated text is taken
- Post-steps cannot modify the response body; the response returned is always the rendered one
- A single step can be marked "continue on failure"; on failure it continues with a fallback variable and does not interrupt the request
- When a post-step fails the request returns 500 `post_steps_failed`, and the reason is written to the call log
  (when the executor itself crashes, the same rule as pre-steps applies: `code` is `internal_error`)
- Variables captured by post-steps are also layered by `scope` (**both are persisted**, the difference is only the scope):
  `scope=global` goes into the **project-level** variable table, visible from the next request on; `scope=interface`
  goes into **this API's** interface-level variable table, readable with `${vars.interface.*}` only from this API's templates,
  invisible to other APIs

**Per-step timeout**: each step is timed separately, default 10 seconds, adjustable per step.

- Timeout range 0.1~30 seconds, set in the "Timeout" input on the step row
- Steps do not borrow time from each other: 10 steps at 10 seconds each means 100 seconds worst case, there is no overall budget
- **The sqlite step timeout really does interrupt the statement** (since 2026-09-28; before that it only reported an error without interrupting).
  On expiry it tries to send one interrupt request to the sqlite driver, and the statement usually stops right away, so the time this step actually
  waited is generally close to the number you entered. A few statements are not guaranteed to stop immediately — one that is almost done may run
  to completion — so it may occasionally overrun slightly; do not take that as the config not working
- **This is a behavior change (2026-09-28), but step success/failure has not changed**: before, expiry only reported an error and the sqlite
  statement kept running to completion, so the step held the connection, the file lock and the thread until it finished and only then handed the error
  to the caller; now expiry really interrupts it and those resources are released immediately. A slow statement configured with 1 second also failed
  before 2026-09-28, it just took until it finished to get the error. So **you do not need to change any config after upgrading**;
  the only change is "failures arrive faster and nothing spins in the background"
- **There is no switch to turn this off**: configs that "keep the old behavior" are not accepted. To get "wait for it to finish even if it overruns",
  the only way is to raise "Timeout" until it really can finish
- If your sqlite statements do other things outside a transaction (extension functions reading/writing files, custom functions making requests),
  they used to finish after the timeout and will now be interrupted — evaluate such statements yourself
- **Raising "Timeout" really works now**: it gives the statement more time to finish, and once it finishes there is no error.
  This is the opposite of before 2026-09-28 — the interrupt was not wired up then, so raising it only stopped the error without shortening the wait
- To shorten the wait you still have to optimize the SQL and reduce reads/writes — the interrupt is only a backstop, not a speedup
- After an interrupt the connection closes normally, with no connection pile-up
- sqlite **write** commit timeouts have another note, see the last item of "Write operations" below
- A step timing out follows that step's failure rule (required → the whole run fails; "continue on failure" checked → skip with the fallback variable)
- Step timeouts follow the step's own config; the data bank operation's own timeout only applies to "Test run" and connectivity tests
- The call log's step detail records the effective timeout in milliseconds for each step
  (open any log under "Call logs" → the drawer's "Steps" tab; requests with no steps configured
  do not show that tab)
- Pre-steps plus post-steps plus rendering exceeding 8000ms in total only logs one warning; the request still returns normally

**Capture rule scope**: which layer each rule writes into is decided by `scope`; **both are persisted**,
the difference is only the scope. Variable names do not support dots.

- **Only the two values `interface` and `global` are recognized**: other values (including an explicit `null`, an empty string, and the legacy
  `bank` / `project`) are **ignored** at runtime — such a rule neither enters the "captured" summary in the response
  nor writes back to any layer; the server logs a warning (`capture_rules has N rules with an invalid scope`).
  This is existing behavior for historical-data compatibility (migration 0051 renamed `bank`/`project` to the new values),
  and creating/editing through the UI never produces such values.

- `scope=interface` (**default**, "Global" unchecked in the UI): writes into **the current API's** interface-level variables,
  read in templates with `${vars.interface.variableName}`; another API cannot see them
- `scope=global` ("Global" checked): writes into the **project-level** variable table, so every API's template can read it with
  `${vars.global.variableName}`; same-name values are overwritten, and the source is recorded as "auto-written"
  (since 2026-10-12 the operation name is no longer recorded; "which operation changed this variable" is in the call log's step detail)
- Values written back by **pre-steps**: **immediately visible** to later templates in the same request (interface level goes into the interface bucket, project level reloads the project bucket)
- Values written back by **post-steps**: visible from the next request on
- When "Global" is unchecked and there is **no interface context** (the operation dialog opened from the global entry): interface level has **nowhere to go**
  and **not a single value** from that rule is written — it is not "degraded to project level", the **whole rule is skipped**;
  in that case **only rules with "Global" checked write**. ⚠️ So do not go looking for a value with `${vars.global.<some interface-level variable>}`;
  it will not appear (look in that API's API variables table instead).
  (The static note line in the dialog has two wordings depending on whether there is an interface context.)
- When a single value exceeds **65535 bytes** the **variable is skipped** (not truncated into the bank: half the content is more misleading than none),
  but **the response still returns normally** — write-back is value-add semantics and does not interrupt the mock on failure
- **The reason for a skip is recorded in the call log's step detail** ("Call logs" → open this log →
  the drawer's "Steps" tab → a row `write variable "X"`, status `skipped`, with
  "not written back because the value is too large: N characters, M bytes, exceeding the 65535-byte single-value limit").
  This is the only place that proves "the value really was too long": it has no row at all in the variable table, so looking only at the list
  makes you think your rule is wrong
- Variable values in the call log's step detail are recorded masked only; passwords and secrets never enter the database
- HTTP callback URLs are likewise recorded only after masking: the `user:pass@` part of the address is removed entirely,
  and the **value** of parameters such as `api_key`, `token`, `password` becomes `***` (parameter names are kept,
  so you can confirm which parameter was carried while troubleshooting); other parameters and the path are kept as-is
- Semicolon parameters in the path (matrix parameters, e.g. `/x;jsessionid=...`) are masked by parameter name too,
  so values such as `sign`/`jsessionid` become `***`
- Known forms that are not covered (do not rely on the premise "there are no usable credentials in the log"):
  - The fragment after `#`, e.g. `#access_token=...`, is kept as-is
  If the callback URL carries credentials in the fragment, use `user:pass@`, a query parameter or a matrix parameter instead.

**Write operations**: after an operation turns on "allow writes", it can execute a single write SQL statement.

- With the switch off, UPDATE cannot be created; read-only operations only allow SELECT
- With the switch on, only self-built datasources are allowed; system data sources are always rejected
- Only a single INSERT / UPDATE / DELETE is allowed; DDL and multiple statements are rejected
- **SQL security boundaries (enforced for both read-only and write operations)**: system schemas/catalogs and metadata tables (`mysql.*`, `information_schema.*`, `performance_schema.*`, `sys.*`, `pg_catalog.*`, `pg_settings`/`pg_roles`/`pg_shadow`, `sqlite_master`/`sqlite_schema`/`pragma_*`), system variables (MySQL `@@...`; PostgreSQL's `@@` full-text search operator remains allowed), dangerous file/config/remote functions (`pg_read_file`, `current_setting`, `readfile`, `load_extension`, `dblink`, `sys_eval`, etc.), and `COPY` are rejected. MySQL and SQLite disallow explicit cross-database queries (only the configured database or SQLite `main`/`temp` is allowed), while PostgreSQL allows same-database business schemas (such as `public.orders`) and blocks system schemas and three-part cross-database qualifiers. AI SQL generation probes table/column metadata through a fixed internal read-only channel without relaxing user SQL gates
- **Mock write-step dual gate**: executing `is_write` database write steps on `/mock/...` endpoints is disabled by default. It requires an administrator to enable “Allow mock steps to execute database writes” (`mock_allow_write_steps`) under Settings → “Outbound security”, AND the caller to supply a project API Token with `write` scope or a project writer JWT via `X-Mock-Token` or `Authorization: Bearer` (`X-Mock-Token` is automatically masked to `***` in call logs). Manual test runs in the Data Bank drawer are unaffected by this toggle
- SELECT and WITH are only allowed for same-source debugging; REPLACE is writable but has no row-count preview
- "Row-count preview" looks at the affected row count first without really changing the database
- An UPDATE / DELETE without WHERE previews as the whole table's row count; add a condition first
- INSERT has no row-count preview
- Multi-table updates (UPDATE/DELETE with JOIN) have no row-count preview
- The read branch (SELECT/WITH goes read-only) is not clamped by the operation's max_rows; it always takes the first 100 rows
- For operations with bind placeholders (`:request.*`/`:response.*`), the row-count preview works when the request carries
  `request_ctx` (`{query, headers, body, path, method}`, the same shape as a mock call),
  which filters the real affected rows by parameter; values are escaped by the driver and not spliced into the SQL
- Without that `request_ctx` the preview returns 400 and names the missing placeholder
  (instead of sending the placeholder to the database as-is and getting an incomprehensible syntax error)
- **A wrong colon is named too** (the write-side counterpart of the last rule in 7.9): for a form missing the prefix such as `SET a = :userId`,
  both preview and execution report "unbound colon placeholder (:userId)".
  The cost of a false positive on the write side is blocking a legitimate write, so this rule only scans code sections,
  and colons in quotes and comments do not count (`SET a = ':userId'` and `SET a = 1 -- :x` both pass)
- **SQLite's native named parameters (`SET a = :name`) are rejected with a name too**, deliberately:
  they are not a supported bind placeholder (only `:request.` / `:response.` are), and letting them through would only give
  SQLite a more incomprehensible error. To pass a value use a form like `:request.query.name`
- **INSERT's two steps do not report the same sentence** (measured): `INSERT INTO t (name) VALUES (:request.query.name)`
  is blocked by "only UPDATE/DELETE support row-count preview (INSERT is unconditionally uncountable)" on the preview side,
  never reaching the placeholder check; the test-run side has no such gate, so it is there that "which placeholder is missing" comes up.
  The same SQL showing different errors in the two places is due to this, not a bug
- Preview is not a real call and has no natural request, so bind values must be passed explicitly;
  the preview-time `response` is always supplied by the caller and is **not** a real upstream response —
  you may hand-write the `"response"` section in the "request context" input box, but do not use it as "replaying the upstream"
- The UI's "Test run" and the red-box preview are both wired to the same `request_ctx` (see the last item of 7.9):
  parameterized writes can walk the full "ask for parameters → red-box row count → execute" flow in the UI, and the
  "which placeholder is missing" on both ends is the same sentence in the same order (authorize first, then the write guard, then the placeholder report)
- With missing context, both preview and execution return 400 and name the missing placeholder, instead of sending the placeholder to the database as-is
  and getting an incomprehensible syntax error; non-`db_query` (API request) operations do not take `request_ctx`
- is_write configured with SELECT: the test run executes (read-only branch), the row-count preview returns 400 (only UPDATE/DELETE can be previewed)
- **sqlite write commit timeouts may report an error after the data has already landed**: the SQL finished long ago, and the timeout happens on
  the small "commit (COMMIT)" step — the error is thrown at the moment of waiting for the commit to return, and the connection waits
  for it to finish before closing. So when you get "sqlite commit did not return within Nms", **this write may already have taken effect**:
  check the data before retrying, do not just resend (auto-increment INSERT, accumulating `UPDATE`, stock deduction and other
  non-idempotent writes would be written twice). Commit time is usually far shorter than SQL execution itself, so optimizing the SQL does nothing for it;
  to shorten commit time, reduce the transaction batch or look at disk I/O
- **The commit step is not interrupted** (unlike the statement timeout above): interrupting an in-flight commit **may** make this write's
  outcome indeterminate — the official docs only promise "when an INSERT/UPDATE/DELETE inside an explicit transaction is interrupted, the whole transaction rolls back",
  and say nothing at all about commit, i.e. there is no documented guarantee. So here we let it finish, trading for "finish means a definite answer":
  when the connection closes it has either committed or rolled back. Exactly because it always finishes does the "may already have taken effect" above hold
- Conversely, **a sqlite write statement timeout (not the commit) leaves no half-written data**: the commit comes after the statement,
  and the statement layer interrupts and returns an error on expiry, so the commit never gets its turn; write operations only allow a single
  `INSERT`/`UPDATE`/`DELETE`/`REPLACE` (`DDL` and multiple statements are not allowed), and sqlite rolls these changes back when interrupted.
  So when you get "sqlite write did not return within Nms", this write did not land

**Naming reference**

| Syntax | Meaning | Visibility |
|------|------|---------|
| `${vars.interface.variableName}` | Interface level: this API's captures + values persisted by this API last time | This API's templates |
| `${vars.global.variableName}` | Project level: manual definitions + captured write-backs | All templates |
| `global.variableName` | The frontend syntax for the **variable name input** in an "Add variable" row (split on submit into a bare name + the scope marker `scope=global`). It is only the manual equivalent of "Global" checked, **not a template reference** — in a template write `${vars.global.variableName}` | Written into the project-level variable table, same-name overwrite |
| `:request.query.field` | Request parameter binding | SQL placeholder |
| `:response.body.path` | Post-step binding | Post-step SQL placeholder |

### 7.11 AI template generation (ai-assist)

Template generation is now part of the unified AI assistant at the bottom right (see chapter 23); the editor card header no longer carries a separate AI button.

- **How to start**: open the assistant on the response template page. It automatically carries the current API and page state; just describe the response you want.
- **Sample hint dialog**: when the assistant determines that this round is template generation, it first opens the "sample hint" dialog. Switch between "sample request / expected sample" and add a note;
  "Generate directly" is the primary button (focused on open, Enter triggers it), while "Generate with sample" is disabled when the text is empty; closing / ESC / clicking the mask all mean generate directly.
- **Generation and validation**: the result is really rendered inside the platform; failures are fed back for repair (up to 3 rounds). Only results that render successfully can be applied.
- **Three ways to land it**: `Apply to editor` (fills the draft only, does not save), `Apply and test run` (saves first, then opens Try It), `Apply and save` (saves and stays in the editor).
  Read-only members can only use "Apply to editor"; test run and save are rejected with the reason.
- **Closing the overlay does not lose the result**: the generation round still enters conversation history; history restores text only, not action cards, so generate another round when you need to apply again.

See §23 for configuration resolution, page context and FAQ.

### 7.12 Delay simulation (delay)

Each template can configure a delay policy (the "Delay policy" dropdown in the editor) to simulate a slow API or a weak network:

| Policy | Behavior |
|------|------|
| No delay | Returns immediately |
| Fixed delay | Waits a fixed number of milliseconds |
| Random range | Uniform random between min~max milliseconds |
| Weak network | Random 800~3000ms (there is a shortcut button in the editor) |

Note: artificial delay is **not counted** in the call log's `latency_ms` field. It only measures rendering.

### 7.13 Asset library and asset responses (assets)

Sidebar "Current project → Asset library" is the media entry point, next to "Global variables". Response templates gain an "Asset"
format used to send back the media stored here. Usage see §9.0 (Try It) and §10.1 (call logs).

**An asset response is a static reference and is never rendered**: with the
"Asset" format the body must be **a whole** static `asset:<positive integer>`
(e.g. `asset:12`): no prefix or suffix other than surrounding whitespace, at
most 10 digits and no larger than 2147483647; no `${...}`, no step-output
reference, and no upstream binding.
The server **never renders** that body; it only serves the asset by id. A URL-type asset created by AI **stores only the address**; the
server **never requests** it (no fetching, no caching).

**Two kinds of asset**

| Type | What the library stores | What happens on the response |
|------|-----------|-------------|
| Local upload | The bytes themselves | Sends the bytes directly |
| External link | Only the address | 302 redirect to that address |

**The asset ID is right in the list**: the asset library list has an "Asset ID" column, right next to "Name", showing
**not the bare number but the whole reference string `asset:<resource ID>` to paste into the response template body** (e.g.
`asset:12`). **One click copies it**, and the toast names which string was copied — there is more than one asset on the page,
so after copying you can paste it straight into an "Asset"-format response body. It is shown in a monospace font because it is a piece of code
rather than a count. This column **also shows and copies for read-only users**: people looking at assets need to reference them in
response templates anyway, and should not need write access first.
(Note the distinction: this column gives the whole `asset:<resource ID>` string, which is different from the number in the "References" column —
the latter is "how many response templates reference it".)

**Finding assets by type and ID**: the asset library page and the "Select asset" dialog in the response editor both have three filters,
laid out in one row: **search asset name** (fuzzy by name), **type** (all types / local upload / external link),
**asset ID**.

- "Asset ID" is an **exact match**: entering `12` returns only the one with id=12. When you already have a reference string
  like `asset:12`, just extract the number and enter it — a fuzzy match would drag in 13, 31 and 135 as well,
  making it harder to find.
- Enter only the number, without the `asset:` prefix. On a bad entry, click "Query" (or press Enter in the ID box)
  and "the asset ID must be a positive integer" appears below the input; then **no request is sent** and the list keeps the previous
  result (it does not clear to a fake "no assets"). The only accepted form is digits; leading and trailing spaces are ignored;
  `1e3`, `+12`, `asset:12` and the like are all rejected.
  (Validation happens **when you click query**, not per keystroke — typing `1` on the way to `12`
  is not interrupted by red text.)
- **The asset library page is "query on click"**: there are "Query" and "Reset" buttons at the right of the filter row.
  Pressing **Enter** in the "search asset name" or "asset ID" box is the shortcut for "Query" with the same effect;
  **changing text, changing the type dropdown and clicking ✕ in an input do not query automatically**. That is how "which conditions the current list corresponds to"
  stays determinate — otherwise the inconsistent temper of "text changes do not query but the dropdown does" would leave people guessing why the list did not change.
  "Reset" clears the three conditions and goes back to page 1 to query again.
  After a **successful** "Upload file" or "Add external link", the page automatically clears the three conditions
  and returns to page 1, so the new asset appears at the top of the list — otherwise a still-active filter
  (or a keyword typed but not yet queried) could exclude it, looking like "uploaded successfully but the list did not refresh".
  (The "Select asset" dialog in the response editor is a different implementation: there Enter queries, and there are no such buttons.)
- The three conditions **apply simultaneously**: e.g. "name contains logo + local upload + ID=12" needs all three to return results.
- Filtering is computed **per project, server-side**, so paging and "N in total" follow the filtered result —
  an asset that definitely exists can only be missing because a filter excludes it (try another type),
  not because it sits on a page you did not reach.

The "Asset ID" column in the "Select asset" dialog is the same implementation as the asset library page, with identical display and copying.

**The "File format" column shows the type**: both the asset library and the "Select asset" dialog have a "File format" column showing this
asset's MIME (e.g. `image/png`). **External-link assets always show `—`**, not
`application/octet-stream` — such links are just an address in the platform's hands with no bytes,
the server **never** requests them, so the platform simply cannot determine "what format it is";
that cell gives the fallback value used when it cannot be determined, not a fact. Showing it would tell users "this is a binary
file", and that conclusion has no basis.

**To see where a link points: just hover**. Hovering the 🔗 icon on an external-link row pops up the **full
address** (monospace, long addresses wrap, and the mouse can move in to select and copy). This tooltip exists on the asset library page
and in the "Select asset" dialog. (On the asset library page the 🔗 itself is still clickable and opens in a new browser tab.)

**Editing an asset**: the asset library's action column has "Edit / Tier / Delete".

- The **Edit** dialog can change the **name**; **external-link assets can also change the URL**. A local upload has no URL
  field — its content is the uploaded bytes, and there is no "pointing anywhere" to speak of.
- Renaming **does not affect** others: templates store `asset:<resource ID>`, not a name or address, and
  the filename used for download was fixed at upload time, so renaming does not change it.
- Changing the URL **does affect** others, in a place completely invisible in the UI: every response template referencing this asset
  **immediately points at the new address**, and your mock consumers silently get different content. So when this
  asset is referenced by N templates, the dialog says so at the top first.
- Read-only users do not see this button (they should not be changing the asset library anyway), but the "Asset ID" column is still visible
  and copyable.
- **Delete and "convert to external link" are blocked by API request operations**: an API request operation in the data bank can use
  an "upload" asset as its **request body** (`binary` sends the whole thing, `form-data` file fields
  send part of it). In that case deleting the asset, or converting it to an external link (which clears the file content), would make that operation
  **silently send an empty body** at runtime — from "I deleted an asset" to "some request body is empty" there would be
  no clue at all. So both actions are rejected, and the message **names which operations**, so you can go to the data
  bank and change their bodies to another format or another asset.
  - The determination is exact: only the asset selected by `binary` and the asset pointed to by a "file" row in `form-data`
    count as references. A number that merely appears in form text does not, so you will not be unable to delete your own asset because of it.
  - **A temporarily disabled file row still counts as a reference**: you can check it back at any time, and then the asset must still exist.

**Preview or download: the asset library is the default, and a response template can override it**. These are layered:

| Location | Control | Scope |
|------|------|---------|
| Asset library action column | A "Preview / Download" slider | This asset's **default** tier |
| Bottom of the response template asset card | **A three-way switch**: follow asset library / preview / download | **Only affects this one template**, does not write back to the asset library |

- Three segments rather than two, for a reason: "follow the asset library" and "I explicitly set it to the same value as the library"
  look identical in the UI, but when someone later changes the tier in the asset library the former follows and the latter does not.
  Only three segments tell them apart.
- The "follow asset library" segment shows the current asset library value in parentheses. **That value is read when the editor opens**
  — if you changed the tier in the asset library without reopening the editor, the old value is still shown here; reopen once.
- Switching to another response format (JSON/XML/HTML/Text) and back returns the three-way switch to "follow asset library".
- In some cases "preview" cannot be selected, and the control explains why:
  - **External-link assets** — the whole group is unavailable. They are always a 302 redirect; there is no such thing as
    "sending the bytes directly".
  - **Formats that are not bitmaps** (PDF, text etc.) — forced to download at runtime. This is a security requirement:
    the platform only renders **whitelisted image types** inline; handing SVG, HTML and the like to the browser to render
    directly is equivalent to letting the other side execute scripts on your domain. So this is not a UI restriction, it is a runtime fact.

**External links are not fetched by the platform**: the server never requests that address, so the server has no SSRF surface,
and internal and loopback addresses are allowed to be stored. On redirect, `Location` is sent as-is (masking happens only on the call log side);
the status code configured on the response template does not apply to URL-type assets, and the redirect is always 302. If the remote site is down or enables hotlink protection,
the asset stops working with it — this is not a platform caching problem; the platform only has that address.

**Where external link bytes come from**: the platform server never touches them (it never requests that URL, otherwise it would be an SSRF primitive).
The asset library list and the preview card only give URL-type assets a **clickable link**, no image — with only an address, bytes cannot be conjured.
In the platform UI, the only way to get bytes is to let **your browser** follow that 302 ("Try It → Test send"),
and for cross-origin it also requires the remote site to return CORS headers to be readable. When the remote site sends no CORS, clicking that link
makes the browser open a new tab itself to fetch it (the address bar is not subject to cross-site restrictions), but what you see then is the remote site's raw response,
not the platform UI. So "sometimes an image appears, sometimes only a link" depends on the remote site, not on the platform being broken, see §9.0.

**Three limits** (a system admin can change them under "System settings → Storage")

| Item | Default | Adjustable range |
|------|------|---------|
| Single file size | 10MB | 1 ~ 32MB |
| Project quota | 200MB | 1 ~ 10240MB |
| Files per request | 10 | 1 ~ 50 |

- **Single-file ceiling up to 32MB**: backed by PostgreSQL `BYTEA` and the `32 MiB` upload body limit (supporting `db`, `local`, and `s3` backends).
- **The quota counts raw bytes, deduplicated per physical object within the project**: uploading the exact same file content multiple times in the same project reuses one underlying storage object via SHA-256 and counts toward the project quota only once (different projects are still metered independently). Next to the
  "used X / limit Y" line on the asset library page there is a ⓘ icon, and **hovering it** shows this note.
- **Pre-check instant upload**: before transferring file bytes on the asset library page, the browser computes the file's SHA-256 hash and calls the pre-check endpoint; if an uploaded asset with the same content and size already exists in a project you are authorized to access, the server links the existing storage object directly and skips sending the file body.
- **Files per request is an API-layer limit**: dropping several files on the asset library page uploads them one by one, serially, one file per request,
  so this item is usually not hit from the page.
- **External links do not consume quota**: they store no bytes, and their size counts as 0.
- **Lowering the quota does not delete existing assets nor block existing assets from being served**, it only blocks new uploads. After exceeding it the asset library page
  turns red with "the admin has lowered the quota".

**What types are accepted**: the type is always judged by the file header; the extension and the browser-supplied content type are not trusted.
html / svg / xhtml / xml / xslt are all rejected — they would execute their scripts in the browser.
The upload itself is not limited to bitmaps; PDF, archives and plain text can all be stored, they just **can only be served as "download"**.

**Display mode**: each row has "Preview / Download" tiers, changeable at any time (renamed from "inline / download" on 2026-10-09,
only the display words changed; the stored value did not move).
Bitmaps preview by default (the response shows the image directly); **local-upload** non-bitmap assets can only download,
and switching them to preview is rejected with
"non-image assets (application/pdf) can only be displayed by download".
This guard only covers local-upload assets: external links store no bytes and that switch does not affect their 302 redirect,
so changing it succeeds and the message above does not appear.

**Delete protection**: an asset referenced by a response template cannot be deleted; the error names them one by one as "API path · response name",
and beyond 10 places it gives the first 10 plus "and N more". Change the `asset:<resource ID>` in those responses first, then delete.
- Reference determination is "`asset:<number>` appears anywhere in the response body", regardless of whether it is inside template syntax.
  A piece of JSON that happens to contain the text `"asset:12"` counts as a reference too.
- This protection is maintained by the write path and **is not an unconditional hard guarantee**: writes that bypass the ORM, dirty existing data,
  or direct database edits can make it inaccurate. Do not treat "cannot delete" as an absolute barrier.

**Using it in a response template**: choose the "Asset" format and click "Choose from asset library" in the asset card
(or "Pick another" when a reference already exists), pick media in the popover, and click "Apply" — only then is the body
written as `asset:<resource ID>`. The reference source is kept under "Reference text" in the asset card; expand it to
hand-write `asset:12`, which works too.
- **Only static numbers are recognized**: interpolated references such as `asset:${vars.global.avatar_id}` are rejected with
  "under the asset format the template must be asset:<resource ID>". Requiring static values is so that "who else is using it"
  can be settled at the moment of deletion.

**Under the asset format the editing area is reduced**, for the same reason: "filling it in would not take effect":
- **Content-Type in response headers is grayed out**: at runtime the type is dispatched from the asset's actual type and the hand-written value is overridden; the row can still be deleted (deleting clears it; dispatch is unaffected while the body is a valid asset reference)
- "Format" is hidden: the body is a single reference `asset:<resource ID>`, and beautifying it as JSON/XML would only break it
- The snippet menu, function library, enlarge, wrap and theme entries are hidden too; version history, comments and copy remain

Removing the reference also resets the delivery mode to "follow asset library" — the old override belonged only to the
removed asset, and keeping it would silently take effect the next time you switch assets.

⚠️ **Since 2026-10-09 there is no "Image" format**. There used to be an "Image" format that inlined base64 **into** the body
(≤64KB); it is retired and only "Asset" remains. The reason is that the two look identical in the UI,
differing only in "inline body" vs "reference", so users had to decide which one they wanted before they could pick correctly; the inline one also carried
a size limit and a whole base64 parsing stack. **Capabilities given up along with it**: generating images dynamically per request (`${...}` working) —
the body under the asset format is not template-rendered (rendering would turn `asset:${…}` into a valid reference and bypass delete protection),
so when you need per-request variation, put several assets in the asset library and split them with match conditions.
If existing data has a template with `response_format='image'`, the migration has already normalized it to "Text" with the body preserved;
reconfigure an asset if you need an image.

**Preview card**: after switching the format to "Asset", the in-card preview area becomes a preview card. It reads the **saved**
body, so with unsaved changes it is grayed out with an explanation, and the image appears only after saving.

**Reference count**: the asset library list page and the "Select asset" popover both have a "References" column, meaning
"how many response templates reference it" — writing it several times in one template still counts as 1. Note that **a reference count of 0 does not
mean it can definitely be deleted**: writes that bypass the ORM make this derived column inaccurate; see the previous paragraph for the real rule of delete protection.

**Permissions**: viewing assets requires project membership; uploading, renaming, changing the display mode and deleting need one level more — **visitors of a public project
are read-only**, with no upload or action buttons (the backend rejects too), the same rule as the "Global variables" page.

Cross-project access is always 404, and returns the same sentence as "asset does not exist", with no distinction.

## 8. Built-in function library (functions)

Every **expression-type** entry in the panel can be test-run directly in the “Function library” drawer. Each
entry below gives its signature, description, and an example call. Results come with line numbers and folding, see §7.10.

The button in the top-right corner of a function card **depends on the entry type; snippet-type entries get none**:

| Entry type | Card top-right | Description |
|------|------|------|
| Expression type (`${...}`, including legacy entries without `kind`) | “Test run” and “Insert” buttons | Behavior differs, see the table below |
| Snippet type (control directives such as `$set` / `$if` / `$repeat` / `$switch` / `$raw`) | Grey “Snippet” badge, **no buttons** | They are JSON structures rather than a single expression: put into the “Run expression” box they cannot run, and inserted at the cursor they are only half a block. Examples are shown as whole multi-line JSON blocks; copy them as-is, see §8.9 |

The two buttons on an expression card behave differently:

| Button | Behavior |
|------|------|
| “Test run” | Fills the example into the “Run expression” box at the bottom of the drawer and executes it for real immediately, **keeping the drawer open**, so you can inspect the output directly and then adjust arguments and rerun |
| “Insert” | Inserts the example snippet at the current cursor position in the response body template editor, then **closes the drawer automatically** and returns focus to the editor, so you can keep writing the template |

> The panel has 10 tabs in total (Random / Identifier / Time / Encode / Faker fake data / Fake-data language /
> Context variables / Control directives / HTTP callbacks / Utilities); sections 8.1~8.9 of this chapter cover them one each:

> “Fake-data language” is inside §8.5, “Context variables” and “Control directives” are §8.8 / §8.9.
> The numbering follows the order of this chapter and does not exactly match the tab order on the panel; find them by name.

### 8.1 Random (random)

| Function | Description | Example call | Example output |
|------|------|---------|---------|
| `random_int(min, max)` | Returns a random integer in the closed interval [min, max] | `${random_int(1, 100)}` | `42` |
| `random_float(min, max, precision=2)` | Random float in [min, max], keeping `precision` decimal places | `${random_float(0, 1, 4)}` | `0.4823` |
| `random_str(length, charset='A-Za-z0-9')` | Random string with a customizable character set | `${random_str(8)}` | `Kd8fJ2xQ` |

> ⚠️ **The second parameter is a “character set”, not a “range”**: `random_str(10, '0-9')` does not generate 10 digits,
> it picks randomly from the three characters `0`, `-`, and `9` — `-` is treated as an ordinary character and yields values like `199-00090--`.
> For digits only write `'0123456789'`; for hexadecimal write `'0123456789abcdef'`; for random mobile numbers use `faker.mobile()` directly.
> (The default character set `'A-Za-z0-9'` also contains `-`, so output can contain `-` even when you do not pass `charset`.)
| `random_choice(items)` | Picks one item at random from the list | `${random_choice(['A','B','C'])}` | `"B"` |
| `random_sample(items, n)` | Draws n items at random without replacement | `${random_sample([1,2,3,4,5], 3)}` | `[2, 5, 1]` |
| `random_bool(true_prob=0.5)` | Returns true/false by probability | `${random_bool(0.8)}` | `true` |
| `random_weighted(items, weights)` | Picks one item by weight | `${random_weighted(['vip','free'], [1, 9])}` | `"free"` |

### 8.2 Identifiers (id)

| Function | Description | Example call | Example output |
|------|------|---------|---------|
| `uuid_v4()` | Generates a UUID v4 | `${uuid_v4()}` | `"550e8400-e29b-41d4-a716-446655440000"` |
| `uuid_short()` | UUID v4 without dashes, first **8 characters** (short id) | `${uuid_short()}` | `"4c32bed0"` |
| `snowflake()` | 64-bit Snowflake ID | `${snowflake()}` | `1523456789012345678` |
| `incr(key='default')` | In-process auto-increment counter | `${incr('order')}` | `1` (next call `2`) |

### 8.3 Time (time)

| Function | Description | Example call | Example output |
|------|------|---------|---------|
| `now()` | Current UTC datetime | `${now()}` | `2026-06-23T10:00:00Z` |
| `now_ms()` | Unix timestamp in milliseconds | `${now_ms()}` | `1750670400123` |
| `now_iso()` | ISO-8601 string | `${now_iso()}` | `"2026-06-23T10:00:00Z"` |
| `date_format(value, fmt)` | Formats a time value | `${date_format(now(), '%Y/%m/%d')}` | `"2026/06/23"` |
| `date_parse(text, fmt)` | String → datetime | `${date_parse('2026-01-01', '%Y-%m-%d')}` | datetime object |
| `date_add(value, days=0, hours=0, minutes=0, seconds=0)` | Adds or subtracts time | `${date_add(now(), days=7)}` | datetime 7 days later |

### 8.4 Encoding and decoding (encode)

| Function | Description | Example call | Example output |
|------|------|---------|---------|
| `md5(value)` | MD5 digest in hex | `${md5('hello')}` | `"5d41402abc4b2a76b9719d911017c592"` |
| `sha1(value)` | SHA1 digest in hex | `${sha1('hello')}` | `"aaf4c61d..."` |
| `sha256(value)` | SHA256 digest in hex | `${sha256('hello')}` | `"2cf24dba..."` |
| `base64_encode(value)` | Base64 encoding | `${base64_encode('hello')}` | `"aGVsbG8="` |
| `base64_decode(text)` | Base64 decoding | `${base64_decode('aGVsbG8=')}` | `"hello"` |
| `url_encode(value)` | URL encoding | `${url_encode('a b')}` | `"a%20b"` |
| `url_decode(text)` | URL decoding | `${url_decode('a%20b')}` | `"a b"` |
| `hex_encode(value)` | Hex encoding | `${hex_encode('hello')}` | `"68656c6c6f"` |
| `hex_decode(text)` | Hex decoding | `${hex_decode('68656c6c6f')}` | `"hello"` |
| `jwt_encode(payload, secret, algorithm='HS256')` | Generates a JWT | `${jwt_encode({'sub':1}, 'k')}` | `"eyJhbGciOi..."` |
| `jwt_decode(token, secret, algorithm='HS256')` | Decodes a JWT | `${jwt_decode(token, 'k')}` | dict |

### 8.5 Faker fake data (faker)

`faker` category covers the full official Faker set. This section lists the **complete method table** (home-grown Chinese
methods expanded inline, official Faker methods folded); the same list is available in the “Faker fake data” tab of the
“Function library” drawer on the right of the workbench, where you can click “Test run” on each entry to see the actual output.

> The method count is authoritative from the number in the “Full faker method table (N)” heading below — that table is
> generated by the script `backend/scripts/gen_manual_locales.py`; the number is computed live from the data source and not hand-written
> here (after upstream methods are added or removed, regenerate and the heading follows on its own).

#### Language: project-level, 3 forms

The language of fake data is **set per project**, under “Project settings → Fake-data language”; new projects default to the interface language used at creation (`zh_CN` for Chinese, `en` for English).

| Form | Which language is used | Notes |
|------|-----------|------|
| `${faker.name()}` | The language from project settings | Use this day to day |
| `${faker("ja_JP").name()}` | The locale given in the parentheses | Affects only this place, does not change project settings |
| `${faker_ja.name()}` | The locale for that language tag | Shorthand with a tag |

To see the language currently in effect: `${faker.locale}`.

<!-- faker-locales:begin -->

#### Full list of available fake-data languages (93 languages)

The “Fake-data language” dropdown in project settings is this table; search by code, Chinese name, English name or native name, and labels follow the UI language.

The tag is the language segment of the locale code (`en_US` → `en`). The 93 locales share 56
unique tags; when several locales share one tag, `${faker_xx}` always resolves to **the row marked ★**;
to target a specific country, pass `${faker("xx_XX")}` explicitly.

| Code | English name | Native name | Language tag | Template form | ★ Default | Notes |
|------|--------|------|----------|----------|--------|------|
| `zh_CN` | Chinese (Simplified) | 简体中文 | `zh` | `${faker_zh.name()}` | ★ |  |
| `zh_TW` | Chinese (Traditional) | 繁體中文 | `zh` | `${faker_zh.name()}` |  |  |
| `ar_AA` | Arabic | العربية | `ar` | `${faker_ar.name()}` | ★ |  |
| `ar_AE` | Arabic (United Arab Emirates) | العربية | `ar` | `${faker_ar.name()}` |  |  |
| `ar_BH` | Arabic (Bahrain) | العربية | `ar` | `${faker_ar.name()}` |  |  |
| `ar_EG` | Arabic (Egypt) | العربية | `ar` | `${faker_ar.name()}` |  |  |
| `ar_JO` | Arabic (Jordan) | العربية | `ar` | `${faker_ar.name()}` |  |  |
| `ar_PS` | Arabic (Palestine) | العربية | `ar` | `${faker_ar.name()}` |  |  |
| `ar_SA` | Arabic (Saudi Arabia) | العربية | `ar` | `${faker_ar.name()}` |  |  |
| `az_AZ` | Azerbaijani | Azərbaycan dili | `az` | `${faker_az.name()}` | ★ |  |
| `bg_BG` | Bulgarian | български език | `bg` | `${faker_bg.name()}` | ★ |  |
| `bn_BD` | Bengali (Bangladesh) | বাংলা | `bn` | `${faker_bn.name()}` | ★ |  |
| `bs_BA` | Bosnian (Bosnia and Herzegovina) | bosanski jezik | `bs` | `${faker_bs.name()}` | ★ |  |
| `cs_CZ` | Czech | čeština | `cs` | `${faker_cs.name()}` | ★ |  |
| `da_DK` | Danish | Dansk | `da` | `${faker_da.name()}` | ★ |  |
| `de` | German | Deutsch | `de` | `${faker_de.name()}` | ★ |  |
| `de_AT` | German (Austria) | Deutsch | `de` | `${faker_de.name()}` |  |  |
| `de_CH` | German (Switzerland) | Deutsch | `de` | `${faker_de.name()}` |  |  |
| `de_DE` | German (Germany) | Deutsch | `de` | `${faker_de.name()}` |  |  |
| `dk_DK` | Danish (legacy code) | Dansk | `dk` | `${faker_dk.name()}` | ★ |  |
| `el_CY` | Greek (Cyprus) | Ελληνικά | `el` | `${faker_el.name()}` | ★ |  |
| `el_GR` | Greek | Ελληνικά | `el` | `${faker_el.name()}` |  |  |
| `en` | English | English | `en` | `${faker_en.name()}` | ★ |  |
| `en_AU` | English (Australia) | English | `en` | `${faker_en.name()}` |  |  |
| `en_BD` | English (Bangladesh) | English | `en` | `${faker_en.name()}` |  |  |
| `en_CA` | English (Canada) | English | `en` | `${faker_en.name()}` |  |  |
| `en_GB` | English (United Kingdom) | English | `en` | `${faker_en.name()}` |  |  |
| `en_IE` | English (Ireland) | English | `en` | `${faker_en.name()}` |  |  |
| `en_IN` | English (India) | English | `en` | `${faker_en.name()}` |  |  |
| `en_MS` | English (Malaysia) | English | `en` | `${faker_en.name()}` |  |  |
| `en_NZ` | English (New Zealand) | English | `en` | `${faker_en.name()}` |  |  |
| `en_PH` | English (Philippines) | English | `en` | `${faker_en.name()}` |  |  |
| `en_PK` | English (Pakistan) | English | `en` | `${faker_en.name()}` |  |  |
| `en_TH` | English (Thailand) | English | `en` | `${faker_en.name()}` |  |  |
| `en_US` | English (United States) | English | `en` | `${faker_en.name()}` |  |  |
| `es` | Spanish | Español | `es` | `${faker_es.name()}` | ★ |  |
| `es_AR` | Spanish (Argentina) | Español | `es` | `${faker_es.name()}` |  |  |
| `es_CA` | Spanish (Canada) | Español | `es` | `${faker_es.name()}` |  |  |
| `es_CL` | Spanish (Chile) | Español | `es` | `${faker_es.name()}` |  |  |
| `es_CO` | Spanish (Colombia) | Español | `es` | `${faker_es.name()}` |  |  |
| `es_ES` | Spanish (Spain) | Español | `es` | `${faker_es.name()}` |  |  |
| `es_MX` | Spanish (Mexico) | Español | `es` | `${faker_es.name()}` |  |  |
| `et_EE` | Estonian | eesti | `et` | `${faker_et.name()}` | ★ |  |
| `fa_IR` | Persian (Iran) | فارسی | `fa` | `${faker_fa.name()}` | ★ |  |
| `fi_FI` | Finnish | suomi | `fi` | `${faker_fi.name()}` | ★ |  |
| `fil_PH` | Filipino | Filipino | `fil` | `${faker_fil.name()}` | ★ |  |
| `fr_BE` | French (Belgium) | Français | `fr` | `${faker_fr.name()}` | ★ |  |
| `fr_CA` | French (Canada) | Français | `fr` | `${faker_fr.name()}` |  |  |
| `fr_CH` | French (Switzerland) | Français | `fr` | `${faker_fr.name()}` |  |  |
| `fr_FR` | French (France) | Français | `fr` | `${faker_fr.name()}` |  |  |
| `fr_QC` | French (Quebec) | Français | `fr` | `${faker_fr.name()}` |  | Deprecated; use fr_CA instead |
| `ga_IE` | Irish | Gaeilge | `ga` | `${faker_ga.name()}` | ★ |  |
| `he_IL` | Hebrew (Israel) | עברית | `he` | `${faker_he.name()}` | ★ |  |
| `hi_IN` | Hindi (India) | हिन्दी | `hi` | `${faker_hi.name()}` | ★ |  |
| `hr_HR` | Croatian | hrvatski | `hr` | `${faker_hr.name()}` | ★ |  |
| `hu_HU` | Hungarian | magyar | `hu` | `${faker_hu.name()}` | ★ |  |
| `hy_AM` | Armenian | Հայերէն | `hy` | `${faker_hy.name()}` | ★ |  |
| `id_ID` | Indonesian | Bahasa Indonesia | `id` | `${faker_id.name()}` | ★ |  |
| `it_CH` | Italian (Switzerland) | Italiano | `it` | `${faker_it.name()}` | ★ |  |
| `it_IT` | Italian | Italiano | `it` | `${faker_it.name()}` |  |  |
| `ja_JP` | Japanese | 日本語 | `ja` | `${faker_ja.name()}` | ★ |  |
| `ka_GE` | Georgian | ქართული | `ka` | `${faker_ka.name()}` | ★ |  |
| `ko_KR` | Korean | 한국어 | `ko` | `${faker_ko.name()}` | ★ |  |
| `la` | Latin | Latina | `la` | `${faker_la.name()}` | ★ |  |
| `lb_LU` | Luxembourgish | Lëtzebuergesch | `lb` | `${faker_lb.name()}` | ★ |  |
| `lt_LT` | Lithuanian | lietuvių kalba | `lt` | `${faker_lt.name()}` | ★ |  |
| `lv_LV` | Latvian | latviešu valoda | `lv` | `${faker_lv.name()}` | ★ |  |
| `mt_MT` | Maltese | Malti | `mt` | `${faker_mt.name()}` | ★ |  |
| `ne_NP` | Nepali | नेपाली | `ne` | `${faker_ne.name()}` | ★ |  |
| `nl_BE` | Dutch (Belgium) | Nederlands | `nl` | `${faker_nl.name()}` | ★ |  |
| `nl_NL` | Dutch | Nederlands | `nl` | `${faker_nl.name()}` |  |  |
| `no_NO` | Norwegian | Norsk | `no` | `${faker_no.name()}` | ★ |  |
| `or_IN` | Odia (India) | ଓଡ଼ିଆ | `or` | `${faker_or.name()}` | ★ |  |
| `pl_PL` | Polish | Polski | `pl` | `${faker_pl.name()}` | ★ |  |
| `pt_BR` | Portuguese (Brazil) | Português | `pt` | `${faker_pt.name()}` | ★ |  |
| `pt_PT` | Portuguese | Português | `pt` | `${faker_pt.name()}` |  |  |
| `ro_RO` | Romanian | Română | `ro` | `${faker_ro.name()}` | ★ |  |
| `ru_RU` | Russian (Russia) | Русский | `ru` | `${faker_ru.name()}` | ★ |  |
| `sk_SK` | Slovak | Slovenčina | `sk` | `${faker_sk.name()}` | ★ |  |
| `sl_SI` | Slovenian | Slovenski | `sl` | `${faker_sl.name()}` | ★ |  |
| `sq_AL` | Albanian | Shqip | `sq` | `${faker_sq.name()}` | ★ |  |
| `sv_SE` | Swedish | Svenska | `sv` | `${faker_sv.name()}` | ★ |  |
| `sw` | Swahili | Kiswahili | `sw` | `${faker_sw.name()}` | ★ |  |
| `ta_IN` | Tamil (India) | தமிழ் | `ta` | `${faker_ta.name()}` | ★ |  |
| `th` | Thai | ไทย | `th` | `${faker_th.name()}` | ★ |  |
| `th_TH` | Thai (Thailand) | ไทย | `th` | `${faker_th.name()}` |  |  |
| `tl_PH` | Tagalog (Philippines) | Tagalog | `tl` | `${faker_tl.name()}` | ★ |  |
| `tr_TR` | Turkish | Türkçe | `tr` | `${faker_tr.name()}` | ★ |  |
| `tw_GH` | Tongan | Lea faka-Tonga | `tw` | `${faker_tw.name()}` | ★ |  |
| `uk_UA` | Ukrainian | Українська | `uk` | `${faker_uk.name()}` | ★ |  |
| `vi_VN` | Vietnamese | Tiếng Việt | `vi` | `${faker_vi.name()}` | ★ |  |
| `yo_NG` | Yoruba (Nigeria) | Yorùbá | `yo` | `${faker_yo.name()}` | ★ |  |
| `zu_ZA` | Zulu (South Africa) | isiZulu | `zu` | `${faker_zu.name()}` | ★ |  |

#### Full faker method table (288 methods)

The table below lists the whole “Faker fake data” category; it maps one-to-one to the
“Function library” drawer on the right of the workbench, where each entry can be test-run to see real output.

Home-grown Chinese methods (the ones most used in templates, 34):

| Function | Description | Example call |
|------|------|---------|
| `faker.address()` | Random detailed Chinese address. | `${faker.address()}` |
| `faker.bank_card()` | Random bank card number. | `${faker.bank_card()}` |
| `faker.bank_card_cn(length=None)` | Random mainland-China bank card number (with Luhn check digit). The check digit is genuinely computed per Luhn. | `${faker.bank_card_cn()}` |
| `faker.binary(length=None)` | Random string of 0/1. | `${faker.binary(8)}` |
| `faker.city()` | Random Chinese city name. | `${faker.city()}` |
| `faker.color_hex()` | Random hexadecimal color value. | `${faker.color_hex()}` |
| `faker.color_name()` | Random color name. | `${faker.color_name()}` |
| `faker.company()` | Random Chinese company name. | `${faker.company()}` |
| `faker.currency_code()` | Random ISO 4217 currency code. | `${faker.currency_code()}` |
| `faker.email()` | Random email address. Home-grown version; native Faker has ascii_email/free_email and other variants. | `${faker.email()}` |
| `faker.file_ext()` | Random file extension (without the dot). | `${faker.file_ext()}` |
| `faker.first_name()` | Random given name (without surname). | `${faker.first_name()}` |
| `faker.id_card()` | Random mainland-China ID card number. Equivalent to id_card_cn(); kept for compatibility with old templates. | `${faker.id_card()}` |
| `faker.id_card_cn()` | Random mainland-China ID card number (with GB11643 check digit). The check digit is genuinely computed per GB11643, not 18 random digits. | `${faker.id_card_cn()}` |
| `faker.ipv4()` | Random IPv4 address. The home-grown version guarantees no overlap with ipv4_private(). | `${faker.ipv4()}` |
| `faker.ipv6()` | Random IPv6 address. | `${faker.ipv6()}` |
| `faker.language_tag()` | Random BCP 47 language tag. | `${faker.language_tag()}` |
| `faker.last_name()` | Random surname. | `${faker.last_name()}` |
| `faker.latitude()` | Random latitude. | `${faker.latitude()}` |
| `faker.longitude()` | Random longitude. | `${faker.longitude()}` |
| `faker.mobile(operator=None)` | Random mainland-China mobile number; the operator can be specified. `operator` accepts 'mobile'/'unicom'/'telecom'; omit it for random. | `${faker.mobile()}` |
| `faker.name()` | Random full name. | `${faker.name()}` |
| `faker.paragraph()` | Random paragraph. The home-grown version goes through Faker’s base provider. | `${faker.paragraph()}` |
| `faker.phone()` | Random phone number (alias of phone_number). | `${faker.phone()}` |
| `faker.phone_number()` | Random phone number. The home-grown version gives a locale-appropriate number by default; it has taken over native Faker’s phone_number. | `${faker.phone_number()}` |
| `faker.plate_cn()` | Random mainland-China license plate number. | `${faker.plate_cn()}` |
| `faker.province()` | Random Chinese province name. | `${faker.province()}` |
| `faker.semver()` | Random semantic version number. | `${faker.semver()}` |
| `faker.sentence()` | Random sentence. The home-grown version goes through Faker’s base provider; short sentences read more naturally in Chinese. | `${faker.sentence()}` |
| `faker.text(max_length=100)` | Random text paragraph with a configurable maximum character count. The minimum is 5 characters (a native Faker limit); the maximum is clamped to 10000 so a single template cannot blow up memory. | `${faker.text(50)}` |
| `faker.unix_timestamp()` | Current Unix timestamp in seconds. | `${faker.unix_timestamp()}` |
| `faker.uscc()` | Random Unified Social Credit Code (18 characters, with check digit). The check digit is genuinely computed per GB32100. | `${faker.uscc()}` |
| `faker.user_agent()` | Random browser User-Agent. | `${faker.user_agent()}` |
| `faker.uuid4()` | Random UUID v4. Equivalent to the built-in uuid_v4(); the separate name just reads better in templates. | `${faker.uuid4()}` |

<details>
<summary>Other 254 official Faker methods (click to expand)</summary>

| Function | Description | Example call |
|------|------|---------|
| `faker.aba()` | Random US bank account number. | `${faker.aba()}` |
| `faker.administrative_unit()` | Random first-level administrative division. | `${faker.administrative_unit()}` |
| `faker.am_pm()` | Random AM/PM. | `${faker.am_pm()}` |
| `faker.android_platform_token()` | Random Android platform token. | `${faker.android_platform_token()}` |
| `faker.ascii_company_email()` | Random ASCII company email. | `${faker.ascii_company_email()}` |
| `faker.ascii_email()` | Random ASCII email. | `${faker.ascii_email()}` |
| `faker.ascii_free_email()` | Random ASCII free email. | `${faker.ascii_free_email()}` |
| `faker.ascii_safe_email()` | Random ASCII safe email (no middle name inserted). | `${faker.ascii_safe_email()}` |
| `faker.bank_country()` | Random bank country code. | `${faker.bank_country()}` |
| `faker.basic_phone_number()` | Random basic phone number (without formatting). | `${faker.basic_phone_number()}` |
| `faker.bban()` | Random BBAN (basic bank account number). | `${faker.bban()}` |
| `faker.boolean(chance_of_getting_true=50)` | Random boolean. | `${faker.boolean()}` |
| `faker.bothify(text='## ??', letters=...)` | Generates a random string from a template (# → digit, ? → letter). | `${faker.bothify()}` |
| `faker.bs()` | Random Base64 string. | `${faker.bs()}` |
| `faker.building_number()` | Random building number. | `${faker.building_number()}` |
| `faker.catch_phrase()` | Random corporate catchphrase. | `${faker.catch_phrase()}` |
| `faker.century()` | Random century. | `${faker.century()}` |
| `faker.chrome(version_from=13, version_to=63, build_from=800, build_to=899)` | Random Chrome version. | `${faker.chrome()}` |
| `faker.city_prefix()` | Random city prefix (North/South, etc.). | `${faker.city_prefix()}` |
| `faker.city_suffix()` | Random city suffix (town/ville, etc.). | `${faker.city_suffix()}` |
| `faker.color(hue=None, luminosity=None, color_format='hex')` | Random color name. | `${faker.color()}` |
| `faker.color_hsl(hue=None, luminosity=None)` | Random HSL color. | `${faker.color_hsl()}` |
| `faker.color_hsv(hue=None, luminosity=None)` | Random HSV color. | `${faker.color_hsv()}` |
| `faker.color_rgb(hue=None, luminosity=None)` | Random RGB color. Returns an RGBColor object, rendered as a string in templates. | `${faker.color_rgb()}` |
| `faker.color_rgb_float(hue=None, luminosity=None)` | Random floating-point RGB color. | `${faker.color_rgb_float()}` |
| `faker.company_email()` | Random company email. | `${faker.company_email()}` |
| `faker.company_suffix()` | Random company suffix (Inc./Ltd., etc.). | `${faker.company_suffix()}` |
| `faker.coordinate(center=None, radius=0.001)` | Random coordinate tuple. | `${faker.coordinate()}` |
| `faker.country()` | Random country name. | `${faker.country()}` |
| `faker.country_calling_code()` | Random international dialing code. | `${faker.country_calling_code()}` |
| `faker.country_code(representation='alpha-2')` | Random two-letter country code. | `${faker.country_code()}` |
| `faker.credit_card_expire(start='now', end='+10y', date_format='%m/%y')` | Random credit card expiry. | `${faker.credit_card_expire()}` |
| `faker.credit_card_full(card_type=None)` | Random full card number (including expiry and CVV). | `${faker.credit_card_full()}` |
| `faker.credit_card_number(card_type=None)` | Random credit card number. | `${faker.credit_card_number()}` |
| `faker.credit_card_provider(card_type=None)` | Random credit card brand. | `${faker.credit_card_provider()}` |
| `faker.credit_card_security_code(card_type=None)` | Random CVV. | `${faker.credit_card_security_code()}` |
| `faker.cryptocurrency()` | Random cryptocurrency. | `${faker.cryptocurrency()}` |
| `faker.cryptocurrency_code()` | Random cryptocurrency code. | `${faker.cryptocurrency_code()}` |
| `faker.cryptocurrency_name()` | Random cryptocurrency name. | `${faker.cryptocurrency_name()}` |
| `faker.csv(header=None, data_columns=..., num_rows=10, include_row_ids=False)` | Random CSV text. | `${faker.csv()}` |
| `faker.currency()` | Random currency code. | `${faker.currency()}` |
| `faker.currency_name()` | Random currency name. | `${faker.currency_name()}` |
| `faker.currency_symbol(code=None)` | Random currency symbol. | `${faker.currency_symbol()}` |
| `faker.current_country()` | Country name of the current language. | `${faker.current_country()}` |
| `faker.current_country_code()` | Two-letter country code of the current language. | `${faker.current_country_code()}` |
| `faker.date(pattern='%Y-%m-%d', end_datetime=None)` | Random date. | `${faker.date()}` |
| `faker.date_between(start_date='-30y', end_date='today', pattern=None)` | Random date between the given start and end dates. | `${faker.date_between()}` |
| `faker.date_between_dates(date_start=None, date_end=None, pattern=None)` | Random date between two dates. | `${faker.date_between_dates()}` |
| `faker.date_object(end_datetime=None)` | Random date object. | `${faker.date_object()}` |
| `faker.date_of_birth(tzinfo=None, minimum_age=0, maximum_age=115, pattern=None)` | Random birth date (defaults to 18–80 years old). | `${faker.date_of_birth()}` |
| `faker.date_this_century(before_today=True, after_today=False, pattern=None)` | Random date within this century. | `${faker.date_this_century()}` |
| `faker.date_this_decade(before_today=True, after_today=False, pattern=None)` | Random date within this decade. | `${faker.date_this_decade()}` |
| `faker.date_this_month(before_today=True, after_today=False, pattern=None)` | Random date within this month. | `${faker.date_this_month()}` |
| `faker.date_this_year(before_today=True, after_today=False, pattern=None)` | Random date within this year. | `${faker.date_this_year()}` |
| `faker.date_time(tzinfo=None, end_datetime=None)` | Random datetime. | `${faker.date_time()}` |
| `faker.date_time_ad(tzinfo=None, end_datetime=None, start_datetime=None)` | Random datetime in the Common Era. | `${faker.date_time_ad()}` |
| `faker.date_time_between(start_date='-30y', end_date='now', tzinfo=None)` | Random datetime between the given start and end. | `${faker.date_time_between()}` |
| `faker.date_time_between_dates(datetime_start=None, datetime_end=None, tzinfo=None)` | Random datetime between two instants. | `${faker.date_time_between_dates()}` |
| `faker.date_time_this_century(before_now=True, after_now=False, tzinfo=None)` | Random datetime within this century. | `${faker.date_time_this_century()}` |
| `faker.date_time_this_decade(before_now=True, after_now=False, tzinfo=None)` | Random datetime within this decade. | `${faker.date_time_this_decade()}` |
| `faker.date_time_this_month(before_now=True, after_now=False, tzinfo=None)` | Random datetime within this month. | `${faker.date_time_this_month()}` |
| `faker.date_time_this_year(before_now=True, after_now=False, tzinfo=None)` | Random datetime within this year. | `${faker.date_time_this_year()}` |
| `faker.day_of_month()` | Random day of the month. | `${faker.day_of_month()}` |
| `faker.day_of_week()` | Random day of the week. | `${faker.day_of_week()}` |
| `faker.dga(year=None, month=None, day=None, tld=None, length=None)` | Random malware domain (for testing your blocking logic). It generates a malware domain sample, for testing your blocking logic. | `${faker.dga()}` |
| `faker.domain_name(levels=1)` | Random domain name. | `${faker.domain_name()}` |
| `faker.domain_word()` | Random domain body word. | `${faker.domain_word()}` |
| `faker.dsv(dialect='faker-csv', header=None, data_columns=..., num_rows=10, include_row_ids=False)` | Random text with a custom delimiter. | `${faker.dsv()}` |
| `faker.ean(length=13, prefixes=...)` | Random EAN barcode. | `${faker.ean()}` |
| `faker.ean13(prefixes=..., leading_zero=None)` | Random 13-digit EAN barcode. | `${faker.ean13()}` |
| `faker.ean8(prefixes=...)` | Random 8-digit EAN barcode. | `${faker.ean8()}` |
| `faker.ein()` | Random US Employer Identification Number (EIN). A US tax ID, available for the US only. | `${faker("en_US").ein()}` |
| `faker.emoji()` | Random emoji. | `${faker.emoji()}` |
| `faker.file_extension(category=None)` | Random file extension (with the dot). | `${faker.file_extension()}` |
| `faker.file_name(category=None, extension=None)` | Random file name. | `${faker.file_name()}` |
| `faker.file_path(depth=1, category=None, extension=None, absolute=True, file_system_rule='linux')` | Random file path. | `${faker.file_path()}` |
| `faker.firefox()` | Random Firefox version. | `${faker.firefox()}` |
| `faker.first_name_female()` | Random female given name. | `${faker.first_name_female()}` |
| `faker.first_name_male()` | Random male given name. | `${faker.first_name_male()}` |
| `faker.first_name_nonbinary()` | Random non-binary given name. | `${faker.first_name_nonbinary()}` |
| `faker.fixed_width(data_columns=None, num_rows=10, align='left')` | Random fixed-width text. | `${faker.fixed_width()}` |
| `faker.free_email()` | Random free email. | `${faker.free_email()}` |
| `faker.free_email_domain()` | Random free email domain. | `${faker.free_email_domain()}` |
| `faker.future_date(end_date='+30d', tzinfo=None, pattern=None)` | A day in the future. | `${faker.future_date()}` |
| `faker.future_datetime(end_date='+30d', tzinfo=None)` | An instant in the future. | `${faker.future_datetime()}` |
| `faker.get_words_list(part_of_speech=None, ext_word_list=None)` | Returns a word list by part of speech. | `${faker.get_words_list()}` |
| `faker.hex_color()` | Random hex color. | `${faker.hex_color()}` |
| `faker.hexify(text='^^^^', upper=False)` | Generates a random hex string from a template. | `${faker.hexify()}` |
| `faker.hostname(levels=1)` | Random hostname. | `${faker.hostname()}` |
| `faker.http_method()` | Random HTTP method. | `${faker.http_method()}` |
| `faker.http_status_code(include_unassigned=True)` | Random HTTP status code. | `${faker.http_status_code()}` |
| `faker.iana_id()` | Random IANA ID. | `${faker.iana_id()}` |
| `faker.iban()` | Random IBAN. | `${faker.iban()}` |
| `faker.image(size=..., image_format='png', hue=None, luminosity=None)` | Random placeholder image (base64 data URI). **Requires Pillow** to run; calling it without Pillow installed raises an error; if you do not need images/XML, use a neighboring method instead. | `${faker.image()}` |
| `faker.image_url(width=None, height=None, placeholder_url=None)` | Random image URL. | `${faker.image_url()}` |
| `faker.internet_explorer()` | Random IE version. | `${faker.internet_explorer()}` |
| `faker.invalid_ssn()` | Random invalid US Social Security Number (for testing validation logic). A deliberately invalid SSN, available for the US only. | `${faker("en_US").invalid_ssn()}` |
| `faker.ios_platform_token()` | Random iOS platform token. | `${faker.ios_platform_token()}` |
| `faker.ipv4_network_class()` | Random IPv4 network class. | `${faker.ipv4_network_class()}` |
| `faker.ipv4_private(network=False, address_class=None)` | Random private-range IPv4 (10./192.168., etc.). | `${faker.ipv4_private()}` |
| `faker.ipv4_public(network=False, address_class=None)` | Random public IPv4. | `${faker.ipv4_public()}` |
| `faker.isbn10(separator='-')` | Random ISBN-10. | `${faker.isbn10()}` |
| `faker.isbn13(separator='-')` | Random ISBN-13. | `${faker.isbn13()}` |
| `faker.iso8601(tzinfo=None, end_datetime=None, sep='T', timespec='auto')` | Random ISO-8601 time string. | `${faker.iso8601()}` |
| `faker.itin()` | Random US Individual Taxpayer Identification Number (ITIN). A US taxpayer ID, available for the US only. | `${faker("en_US").itin()}` |
| `faker.job()` | Random job title. | `${faker.job()}` |
| `faker.json(data_columns=None, num_rows=10, indent=None)` | Random JSON text. | `${faker.json()}` |
| `faker.json_bytes(data_columns=None, num_rows=10, indent=None)` | Random JSON byte string. | `${faker.json_bytes()}` |
| `faker.language_code()` | Random ISO 639-1 language code. | `${faker.language_code()}` |
| `faker.language_name()` | Random language name. | `${faker.language_name()}` |
| `faker.last_name_female()` | Random female surname. | `${faker.last_name_female()}` |
| `faker.last_name_male()` | Random male surname. | `${faker.last_name_male()}` |
| `faker.last_name_nonbinary()` | Random non-binary surname. | `${faker.last_name_nonbinary()}` |
| `faker.latlng()` | Random latitude/longitude tuple. | `${faker.latlng()}` |
| `faker.lexify(text='????', letters=...)` | Generates a random letter string from a template. | `${faker.lexify()}` |
| `faker.license_plate()` | Random license plate number (localized by language). | `${faker.license_plate()}` |
| `faker.linux_platform_token()` | Random Linux platform token. | `${faker.linux_platform_token()}` |
| `faker.linux_processor()` | Random Linux processor name. | `${faker.linux_processor()}` |
| `faker.local_latlng(country_code='US', coords_only=False)` | Local random latitude/longitude tuple. | `${faker.local_latlng()}` |
| `faker.localized_ean(length=13)` | Language-localized EAN barcode. | `${faker.localized_ean()}` |
| `faker.localized_ean13()` | Language-localized 13-digit EAN barcode. | `${faker.localized_ean13()}` |
| `faker.localized_ean8()` | Language-localized 8-digit EAN barcode. | `${faker.localized_ean8()}` |
| `faker.location_on_land(coords_only=False)` | Random land location coordinates. | `${faker.location_on_land()}` |
| `faker.mac_address(multicast=False)` | Random MAC address. | `${faker.mac_address()}` |
| `faker.mac_platform_token()` | Random macOS platform token. | `${faker.mac_platform_token()}` |
| `faker.mac_processor()` | Random Mac processor name. | `${faker.mac_processor()}` |
| `faker.md5(raw_output=False)` | MD5 hex digest of random content. Equivalent to the built-in md5(); writing ${md5(...)} directly in the template is shorter. | `${faker.md5()}` |
| `faker.military_apo()` | Random US military APO address. US military APO/FPO address format, available for the US only. | `${faker("en_US").military_apo()}` |
| `faker.military_dpo()` | Random US military DPO address. US military DPO address format, available for the US only. | `${faker("en_US").military_dpo()}` |
| `faker.military_ship()` | Random warship address. Warship address format, available for the US only. | `${faker("en_US").military_ship()}` |
| `faker.military_state()` | Random US military state code. US military state code, available for the US only. | `${faker("en_US").military_state()}` |
| `faker.mime_type(category=None)` | Random MIME type. | `${faker.mime_type()}` |
| `faker.month()` | Random month number. | `${faker.month()}` |
| `faker.month_name()` | Random month name. | `${faker.month_name()}` |
| `faker.msisdn()` | Random MSISDN (mobile station international subscriber number). | `${faker.msisdn()}` |
| `faker.name_female()` | Random female full name. | `${faker.name_female()}` |
| `faker.name_male()` | Random male full name. | `${faker.name_male()}` |
| `faker.name_nonbinary()` | Random non-binary full name. | `${faker.name_nonbinary()}` |
| `faker.nic_handle(suffix='FAKE')` | Random NIC handle. | `${faker.nic_handle()}` |
| `faker.nic_handles(count=1, suffix='????')` | Random list of NIC handles. | `${faker.nic_handles()}` |
| `faker.null_boolean()` | Random True/False/None. | `${faker.null_boolean()}` |
| `faker.numerify(text='###')` | Generates a random digit string from a template. | `${faker.numerify()}` |
| `faker.opera()` | Random Opera version. | `${faker.opera()}` |
| `faker.paragraphs(nb=3, ext_word_list=None)` | Random several paragraphs. The parameter is paragraph_count. | `${faker.paragraphs()}` |
| `faker.passport_dates(birthday=...)` | Random passport issue/expiry date range. | `${faker.passport_dates()}` |
| `faker.passport_dob()` | Random birth date on a passport. | `${faker.passport_dob()}` |
| `faker.passport_full()` | Random complete passport record (dict). Returns a dict. | `${faker.passport_full()}` |
| `faker.passport_gender(seed=0)` | Random passport gender marker. | `${faker.passport_gender()}` |
| `faker.passport_number()` | Random passport number. | `${faker.passport_number()}` |
| `faker.passport_owner(gender='X')` | Random passport holder name. | `${faker.passport_owner()}` |
| `faker.password(length=10, special_chars=True, digits=True, upper_case=True, lower_case=True)` | Random password. | `${faker.password()}` |
| `faker.past_date(start_date='-30d', tzinfo=None, pattern=None)` | A day in the past. | `${faker.past_date()}` |
| `faker.past_datetime(start_date='-30d', tzinfo=None)` | An instant in the past. | `${faker.past_datetime()}` |
| `faker.port_number(is_system=False, is_user=False, is_dynamic=False)` | Random port number. | `${faker.port_number()}` |
| `faker.postalcode()` | Random postal code (US spelling). Uses the local format when a local implementation exists; under Chinese it falls back to a US ZIP code. | `${faker.postalcode()}` |
| `faker.postalcode_in_state(state_abbr=None)` | Random postal code for a state (US only). | `${faker.postalcode_in_state()}` |
| `faker.postalcode_plus4()` | Random ZIP+4 postal code (US only). | `${faker.postalcode_plus4()}` |
| `faker.postcode()` | Random postal code. Generic postal code; Chinese has a local implementation. | `${faker.postcode()}` |
| `faker.postcode_in_state(state_abbr=None)` | Random postal code for a state (US only). | `${faker.postcode_in_state()}` |
| `faker.prefix()` | Random name prefix (Mr./Dr., etc.). | `${faker("en_US").prefix()}` |
| `faker.prefix_female()` | Random female name prefix. | `${faker("en_US").prefix_female()}` |
| `faker.prefix_male()` | Random male name prefix. | `${faker("en_US").prefix_male()}` |
| `faker.prefix_nonbinary()` | Random non-binary name prefix. | `${faker("en_US").prefix_nonbinary()}` |
| `faker.pricetag()` | Random price tag. | `${faker.pricetag()}` |
| `faker.profile(fields=None, sex=None)` | Random complete profile (dict). Returns a dict; in a JSON response template you can reference its keys directly. | `${faker.profile()}` |
| `faker.psv(header=None, data_columns=..., num_rows=10, include_row_ids=False)` | Random Icelandic personal identity number. | `${faker.psv()}` |
| `faker.pybool(truth_probability=50)` | Random Python boolean. | `${faker.pybool()}` |
| `faker.pydecimal(left_digits=None, right_digits=None, positive=None, min_value=None, max_value=None)` | Random Decimal. | `${faker.pydecimal()}` |
| `faker.pydict(nb_elements=10, variable_nb_elements=True, value_types=None, allowed_types=None)` | Random dict. | `${faker.pydict()}` |
| `faker.pyfloat(left_digits=None, right_digits=None, positive=None, min_value=None, max_value=None)` | Random float. | `${faker.pyfloat()}` |
| `faker.pyint(min_value=0, max_value=9999, step=1)` | Random int. | `${faker.pyint()}` |
| `faker.pyiterable(nb_elements=10, variable_nb_elements=True, value_types=None, allowed_types=None)` | Random iterable. | `${faker.pyiterable()}` |
| `faker.pylist(nb_elements=10, variable_nb_elements=True, value_types=None, allowed_types=None)` | Random list. | `${faker.pylist()}` |
| `faker.pyobject(object_type=None)` | Random object (may be None). | `${faker.pyobject()}` |
| `faker.pyset(nb_elements=10, variable_nb_elements=True, value_types=None, allowed_types=None)` | Random set. | `${faker.pyset()}` |
| `faker.pystr(min_chars=None, max_chars=20, prefix='', suffix='')` | Random str. | `${faker.pystr()}` |
| `faker.pystr_format(string_format=..., letters=...)` | Formatted random string. | `${faker.pystr_format()}` |
| `faker.pystruct(count=10, value_types=None, allowed_types=None)` | Random named tuple. | `${faker.pystruct()}` |
| `faker.pytimezone()` | Random timezone object. | `${faker.pytimezone()}` |
| `faker.pytuple(nb_elements=10, variable_nb_elements=True, value_types=None, allowed_types=None)` | Random tuple. | `${faker.pytuple()}` |
| `faker.random_choices(elements=..., length=None)` | Picks several elements at random by weight. Faker’s own weighted sampling, equivalent to the built-in random_weighted(). | `${faker.random_choices()}` |
| `faker.random_digit()` | Random single digit (0–9). | `${faker.random_digit()}` |
| `faker.random_digit_above_two()` | Random digit from 2–9. | `${faker.random_digit_above_two()}` |
| `faker.random_digit_not_null()` | Random digit from 1–9. | `${faker.random_digit_not_null()}` |
| `faker.random_digit_not_null_or_empty()` | Random empty string or a digit from 1–9. | `${faker.random_digit_not_null_or_empty()}` |
| `faker.random_digit_or_empty()` | Random empty string or a digit from 0–9. | `${faker.random_digit_or_empty()}` |
| `faker.random_element(elements=...)` | Picks one element at random from the given sequence. Faker’s own random pick, equivalent to the built-in random_choice(). | `${faker.random_element()}` |
| `faker.random_elements(elements=..., length=None, unique=False, use_weighting=None)` | Picks several elements from the given sequence (list). | `${faker.random_elements()}` |
| `faker.random_int(min=0, max=9999, step=1)` | Random integer. Faker’s own random integer, equivalent to the built-in random_int(). | `${faker.random_int()}` |
| `faker.random_letter()` | Random single letter. | `${faker.random_letter()}` |
| `faker.random_letters(length=16)` | Random several letters. The parameter letter_count is the number of letters. | `${faker.random_letters()}` |
| `faker.random_lowercase_letter()` | Random lowercase letter. | `${faker.random_lowercase_letter()}` |
| `faker.random_number(digits=None, fix_len=False)` | Random number (including decimals). Faker’s own random number (including decimals). | `${faker.random_number()}` |
| `faker.random_sample(elements=..., length=None)` | Random sampling without replacement. Faker’s own sampling without replacement, equivalent to the built-in random_sample(). | `${faker.random_sample()}` |
| `faker.random_uppercase_letter()` | Random uppercase letter. | `${faker.random_uppercase_letter()}` |
| `faker.randomize_nb_elements(number=10, le=False, ge=False, min=None, max=None)` | Randomly shuffles and truncates elements. | `${faker.randomize_nb_elements()}` |
| `faker.rgb_color()` | Random RGB color string. | `${faker.rgb_color()}` |
| `faker.rgb_css_color()` | Random CSS color. | `${faker.rgb_css_color()}` |
| `faker.ripe_id()` | Random RIPE network ID. | `${faker.ripe_id()}` |
| `faker.safari()` | Random Safari version. | `${faker.safari()}` |
| `faker.safe_color_name()` | Random safe color name. | `${faker.safe_color_name()}` |
| `faker.safe_domain_name()` | Random safe domain name. | `${faker.safe_domain_name()}` |
| `faker.safe_email()` | Random safe email (no middle name inserted). | `${faker.safe_email()}` |
| `faker.safe_hex_color()` | Random safe hex color. | `${faker.safe_hex_color()}` |
| `faker.sbn9(separator='-')` | Random SBN-9 book number. | `${faker.sbn9()}` |
| `faker.secondary_address()` | Random apartment/suite number. | `${faker.secondary_address()}` |
| `faker.sentences(nb=3, ext_word_list=None)` | Random several sentences. The parameter is sentence_count. | `${faker.sentences()}` |
| `faker.sha1(raw_output=False)` | SHA1 hex digest of random content. Equivalent to the built-in sha1(). | `${faker.sha1()}` |
| `faker.sha256(raw_output=False)` | SHA256 hex digest of random content. Equivalent to the built-in sha256(). | `${faker.sha256()}` |
| `faker.simple_profile(sex=None)` | Random simplified profile (dict). | `${faker.simple_profile()}` |
| `faker.slug(value=None)` | Random slug (URL-friendly string). | `${faker.slug()}` |
| `faker.ssn(taxpayer_identification_number_type='SSN')` | Random US Social Security Number. A US Social Security Number; for a Chinese ID card use id_card_cn(). | `${faker.ssn()}` |
| `faker.state()` | Random state/province name. Only available for languages with a local administrative-division implementation (such as de_DE/it_IT/pt_BR); under Chinese and Japanese it raises an error instead of giving you a US state name. | `${faker("de_DE").state()}` |
| `faker.state_abbr(include_territories=True, include_freely_associated_states=True)` | Random state/province abbreviation. As above, only some languages have a local implementation. | `${faker("it_IT").state_abbr()}` |
| `faker.street_address()` | Random street address. | `${faker.street_address()}` |
| `faker.street_name()` | Random street name. | `${faker.street_name()}` |
| `faker.street_suffix()` | Random street suffix. | `${faker.street_suffix()}` |
| `faker.suffix()` | Random name suffix (Jr./III, etc.). | `${faker("en_US").suffix()}` |
| `faker.suffix_female()` | Random female name suffix. | `${faker("en_US").suffix_female()}` |
| `faker.suffix_male()` | Random male name suffix. | `${faker("en_US").suffix_male()}` |
| `faker.suffix_nonbinary()` | Random non-binary name suffix. | `${faker("en_US").suffix_nonbinary()}` |
| `faker.swift(length=None, primary=False, use_dataset=False)` | Random SWIFT/BIC code. | `${faker.swift()}` |
| `faker.swift11(primary=False, use_dataset=False)` | Random 11-digit SWIFT code. | `${faker.swift11()}` |
| `faker.swift8(use_dataset=False)` | Random 8-digit SWIFT code. | `${faker.swift8()}` |
| `faker.tar(uncompressed_size=65536, num_files=1, min_file_size=4096, compression=None)` | Random tar archive (bytes). | `${faker.tar(65536)}` |
| `faker.texts(nb_texts=3, max_nb_chars=200, ext_word_list=None)` | Random several text blocks. The parameter is text_count. | `${faker.texts()}` |
| `faker.time(pattern='%H:%M:%S', end_datetime=None)` | Random time (string). | `${faker.time()}` |
| `faker.time_delta(end_datetime=None)` | Random time interval (timedelta). | `${faker.time_delta()}` |
| `faker.time_object(end_datetime=None)` | Random time object. | `${faker.time_object()}` |
| `faker.time_series(start_date='-30d', end_date='now', precision=None, distrib=None, tzinfo=None)` | Random time series. | `${faker.time_series()}` |
| `faker.timezone()` | Random timezone. | `${faker.timezone()}` |
| `faker.tld()` | Random top-level domain. | `${faker.tld()}` |
| `faker.tsv(header=None, data_columns=..., num_rows=10, include_row_ids=False)` | Random TSV text. | `${faker.tsv()}` |
| `faker.unix_device(prefix=None)` | Random Unix device name. | `${faker.unix_device()}` |
| `faker.unix_partition(prefix=None)` | Random Unix partition name. | `${faker.unix_partition()}` |
| `faker.unix_time(end_datetime=None, start_datetime=None)` | Random Unix time (datetime). | `${faker.unix_time()}` |
| `faker.upc_a(upc_ae_mode=False, base=None, number_system_digit=None)` | Random UPC-A barcode. | `${faker.upc_a()}` |
| `faker.upc_e(base=None, number_system_digit=None, safe_mode=True)` | Random UPC-E barcode. | `${faker.upc_e()}` |
| `faker.uri(schemes=None, deep=None)` | Random URI. | `${faker.uri()}` |
| `faker.uri_extension()` | Random URI extension. | `${faker.uri_extension()}` |
| `faker.uri_page()` | Random URI page fragment. | `${faker.uri_page()}` |
| `faker.uri_path(deep=None)` | Random URI path. | `${faker.uri_path()}` |
| `faker.url(schemes=None)` | Random URL. | `${faker.url()}` |
| `faker.user_name()` | Random username. | `${faker.user_name()}` |
| `faker.vin()` | Random Vehicle Identification Number. | `${faker.vin()}` |
| `faker.windows_platform_token()` | Random Windows platform token. | `${faker.windows_platform_token()}` |
| `faker.word(part_of_speech=None, ext_word_list=None)` | Random single word. The word list comes from the locale’s own provider. | `${faker.word()}` |
| `faker.words(nb=3, ext_word_list=None, part_of_speech=None, unique=False)` | Random several words. The parameter nb is the number of words. | `${faker.words()}` |
| `faker.xml(nb_elements=10, variable_nb_elements=True, value_types=None, allowed_types=None)` | Random XML text. **Requires xmltodict** to run; calling it without xmltodict installed raises an error; if you do not need images/XML, use a neighboring method instead. | `${faker.xml()}` |
| `faker.year()` | Random year. | `${faker.year()}` |
| `faker.zip(uncompressed_size=65536, num_files=1, min_file_size=4096, compression=None)` | Random zip archive (bytes). | `${faker.zip(65536)}` |
| `faker.zipcode()` | Random ZIP code (US-style). 35 languages have a local postal-code format (ja_JP gives 655-1009 and the like); under Chinese it falls back to a US ZIP code, use postcode() if you need a local one. | `${faker.zipcode()}` |
| `faker.zipcode_in_state(state_abbr=None)` | Random ZIP for a state (US only). | `${faker.zipcode_in_state()}` |
| `faker.zipcode_plus4()` | Random ZIP+4 postal code (US only). | `${faker.zipcode_plus4()}` |

</details>

<!-- faker-locales:end -->

#### Three pitfalls you must know

1. **When a language has no such concept it raises an error rather than giving you another country’s data.** For example `state()`
   (state/province name) errors under Chinese, Japanese, and Korean — Chinese uses “省”, Japanese uses “府県”, and giving a
   US state name would be wrong data rather than approximate data. The error message lists which languages are available.
   `zipcode()` / `postalcode()` are **generic concepts** and do not error, but under Chinese they fall back to US
   ZIP codes; if you need a local postal code use `postcode()` (Chinese has a local implementation).

2. **A few fields are unique to English-speaking countries** and only work with an explicit locale:
   `${faker("en_US").ein()}` (US employer identification number), `${faker("en_US").itin()}`,
   `${faker("en_US").military_apo()}` (US military APO address),
   `${faker("en_US").invalid_ssn()}` (**deliberately invalid** SSN, for testing validation logic).
   For a Chinese ID card use `faker.id_card_cn()`.

3. **Some methods depend on optional libraries and raise an error if you call them without the library installed**: `faker.image()` needs Pillow,
   `faker.xml()` needs xmltodict. For the vast majority of cases `faker.image_url()` and
   `faker.url()` are enough.

> To see a function’s actual output: open the “Function library” drawer on the right of the workbench and click “Test run” in the top-right corner of the function card.

### 8.6 HTTP callbacks (http)

| Function | Description | Example call | Example output |
|------|------|---------|---------|
| `http_get(url, headers=None, timeout=3)` | GET request, returns `{status, headers, text, json}`; returns None when the request fails; intranet addresses are blocked | `${http_get('https://example.com')}` | `{"status": 200, ...}` |
| `http_post(url, json=None, data=None, headers=None, timeout=3)` | POST request, returns the same shape; returns None when the request fails | `${http_post('https://example.com', json={'a':1})}` | Same as above |
| `http_request(method, url, json=None, data=None, headers=None, timeout=3)` | Generic HTTP request, returns the same shape; returns None when the request fails | `${http_request('PUT', 'https://example.com')}` | Same as above |
| `http_try(url, headers=None, timeout=3, method='GET', json=None, data=None)` | Non-throwing request: both success and failure return `{ok, status, headers, text, json, error}`; when `ok=false`, `error` is a typed reason (such as `invalid_url` / `ssrf_blocked` / `http_status`) and nothing is raised; `text` is the raw response payload and `json` is the parsed object only for JSON responses | `${http_try('https://example.com')}` | `{"ok": true, "status": 200, ...}` |
| `http_require(url, headers=None, timeout=3, method='GET', json=None, data=None)` | Strict request: success returns `{status, headers, text, json}`; any failure (including status>=400) raises `template_effect_failed`; `text` is the raw response payload and `json` is the parsed object only for JSON responses | `${http_require('https://example.com')}` | `{"status": 200, ...}` |

### 8.7 Utilities (utils)

| Function | Description | Example call | Example output |
|------|------|---------|---------|
| `json_dumps(obj, ensure_ascii=False)` | Object → JSON string | `${json_dumps({'a':1})}` | `'{"a":1}'` |
| `json_parse(text)` | JSON string → object | `${json_parse(request.raw_body).x}` | Reads a field from `raw_body` |
| `default(value, fallback)` | Fallback for empty values | `${default(request.query.x, 'N/A')}` | `"N/A"` |
| `len(x)` | Length | `${len([1,2,3])}` | `3` |
| `range(start, stop, step=1)` | Integer sequence | `${range(1, 5)}` | `[1,2,3,4]` |
| `sum(iterable)` | Sum | `${sum([1,2,3])}` | `6` |
| `max(iterable)` | Maximum | `${max([3,1,2])}` | `3` |
| `min(iterable)` | Minimum | `${min([3,1,2])}` | `1` |

### 8.8 Context variables (context)

The panel has 15 entries, and they are all about **reading values**: the context the request itself carries. This chapter does not repeat each one;
the full list is in the “Context variables” tab, and the semantics are in **§7.2 Request context**:

- `request.*` (method / path / client_ip / headers / query / path_params / body / raw_body / form)
- `path.x` / `path_params.x` (path parameters)
- `vars.interface.x` (API-level: variables of this API) / `vars.global.x` (project-level variables) / `vars.<custom>.x` (custom namespace, boundaries in the `default()` note in §7.2)
- `upstream.api[<id>].body.x` / `upstream.example[<id>].body.x` (upstream response snapshot, see §7.9b)

All 15 are **expression type**, written `${...}`, with “Test run” and “Insert” buttons in the card’s top-right corner.
The examples for `vars.*` and `upstream.*` already use `default()` as a fallback — the panel’s “Test run” does not run
pre-steps; it only sees values already persisted for the current project/API and the most recent upstream snapshot in
the project. A value captured during the current request but not yet persisted still reports “variable undefined”, so
keep the fallback in these examples.

### 8.9 Control directives (directive)

The panel has 8 entries; they are **template snippets** (`$set` / `$if` / `$switch` / `$raw` / `${repeat}` /
`$${` escaping), not expressions that can be evaluated on their own. The full list and syntax are in the “Control
directives” tab, and each is explained in **§7.3 `$set` / §7.4 `$if` / §7.5 `$repeat` / §7.6 `$switch` /
§7.7 `$raw` / §7.8 escaping**.

That is why these 8 cards **have only a grey “Snippet” badge in the top-right corner and no buttons**: put into the “Run expression” box
they cannot run, and inserted at the cursor they are only half a JSON block. Examples are shown as whole multi-line JSON blocks; copy them into the template.

> To see a function’s actual output: open the “Function library” drawer on the right of the workbench and click “Test run” in the top-right corner of the function card
> (the 8 control directives do not have this button, see §8.9).


---

## 9. Try It drawer (try-runner)

The “Try It” drawer on the right of the API detail page has **two verification paths**; tell them apart first:

- **Live preview, render only, no log**: the “Live preview” below the editor goes through the template preview API and only renders. No call log entry is written for it. External callbacks such as `http_get` in the template do fire for real.
- **“Send test request”, a real call**: clicking “Send test request” in the drawer hits a real mock endpoint once. It goes through the full match-and-render chain,
  and **produces a call log**. External HTTP callbacks in the template also fire for real.

Both paths show status / headers / body; when debugging template routes,
trust the result of “Send test request” (it is equivalent to a real call). The body is a code box with line numbers and folding, see §7.10.

### 9.0 Image and attachment responses (how they display, and why) (image-responses)

When the response template uses the “Asset” format, “Send test request” **does not go through the text channel** —
decoding binary as text only yields garbage. There are three behaviors by response type:

| Response | What the drawer shows |
|---|---|
| Bitmap (png / jpeg / gif / webp / bmp / ico) | Shows the image directly; click “Response headers” to see the full response headers |
| Attachment-like content (PDF, archives, SVG, anything that is not a bitmap) | “The response is attachment-like content and is not rendered inline” + a **Download** link; the file name comes from the response headers |
| Redirect to an external address (URL-type asset) | An extra line “The response redirected; the content below is from the redirect target: `<address>`”, **the address is clickable**; the target content is still displayed as described in the two rows above |

The split is based on response **headers**, not on the format: anything with `Content-Disposition: attachment` goes to download,
a Content-Type inside the bitmap allowlist goes to image, everything else goes to text. So if you hand-write an
`attachment` in the response headers of an ordinary template, it enters the download channel too.

A few things to know:

- **What happens on a redirect**: the browser **follows** the redirect.
  - Same-origin redirect (e.g. `/step1` redirects to a `/step2` two-step mock, or to a login page): the target content is shown as usual,
    and the drawer gets an extra line at the top telling you “what you see is actually the target”.
  - Cross-origin redirect where the other site **allows** cross-site access (returns CORS headers): the browser can fetch the target bytes,
    so a bitmap target shows an image and an attachment offers a download — the notice line and the clickable link are still there.
  - Cross-origin redirect where the other site **does not allow** cross-site access: the browser blocks it, and it shows
    “Request failed: the browser received no response…” plus the most likely cause. At this point only the
    **clickable link** in the notice line lets you open it directly in a browser tab (the browser address bar is not subject to cross-site restrictions).
- **The platform does not fetch on your behalf**: the server **never** requests that external address (so the server has no SSRF surface,
  and internal addresses are allowed to be stored). **Your browser** fetches the bytes, and only if the other site returns CORS headers.
  That is why the cross-origin case sometimes shows an image and sometimes only a link.
- **Inline rendering is still allowlisted**: SVG, PDF, and the like are download-only and are never drawn under the platform’s domain.
  SVG matters most: it can carry scripts, and rendering it under the platform’s own domain would be stored XSS.
- **History keeps only a one-line summary**, not the image bytes. Byte form is recorded as
  `image/png · 41B · sha256:1c8fba2b`; redirect form as `302 → <masked address>`, see §10.1.

### 9.1 Smart prefill (request parameters ready on open) (smart-prefill)

When you click “Try It” to open the drawer, the platform **automatically prefills** the request information needed to hit the current template, to save typing:

- **Method / request URL**: aligned automatically with the owning API’s method and path. Path parameters such as `/orders/{id}` get placeholder values.
- **headers / query**: filled from the template’s match conditions. If the match condition is header `num` equals `1`,
  the simulated request automatically carries `num: 1`.
- **body**: composed in two layers.
  1. **Match-condition fill**: `match_body` conditions are expanded along their nested paths, values are type-restored.
     A condition value `"true"` is filled back as boolean `true`, `"5"` as number `5`. Matching compares stringified values, so both forms match.
  2. **Template-reference generation**: scans `request.body.*` references in the template and generates suggested values:
     - `default(request.body.num, 3)` → use the default value `3` directly (most accurate)
     - `${repeat(request.body.num)}` → generate the number `3` (repeat-count semantics)
     - `${repeat(request.body.items, as='it')}` → generate the array `[1, 2, 3]`
     - everything else is guessed from the field name: `page`→`1`, `num/count/total`→`3`,
       `size/limit`→`10`, `*id`→`"1"`, `name/user`→`"demo"`

For example, if the template is `["${repeat(request.body.num)}", {"i": "${index}"}]` and the match conditions include header `num` equals 1.
Opening Try It prefills: method and path ready, header carries `num=1`, body is `{"num": 3}`.
Click “Send test request” to verify.

> **Only fills gaps, never overwrites**: headers, query, and body keys you filled in are not overwritten by prefill.
> When body is already valid JSON, new keys are merged in by depth. If you changed the template and want to refill from the new conditions, close the drawer and click “Try It” again.
> Keys you already filled stay.

### 9.2 The four request body formats (same as data bank “API request”) (body-formats)

The Body tab of “Try It” has four format buttons at the top, with exactly the same semantics as the
Body of “Data bank → New → API request”:

| Format | How it is sent | Content-Type |
|---|---|---|
| `none` | No body (switch away and back, what you typed is still there) | Not set |
| `form-data` | Key-value rows → the browser encodes with `FormData`, boundary generated automatically | **Do not write it by hand** (writing it conflicts) |
| `x-www-form-urlencoded` | Key-value rows → `a=1&b=2` | Written automatically as `application/x-www-form-urlencoded` |
| `raw` | Raw text (JSON / Text / XML subtype selectable on the right) | Written automatically by subtype |

A few things to know:

- **Key-value rows can be disabled**: unchecked rows are not sent, but they stay in the table so you can fix and re-check them.
- **Disabled rows do not count as “duplicate parameters”**: the duplicate-key warning in the Params tab only counts rows that are actually sent.
- **Switching format does not lose content**: switching from `raw` to `urlencoded` and back keeps the original body.
- **`form-data` file fields** can only use **uploaded** assets from the asset library (URL-type assets store no bytes).
- **Switching to `none` / `form-data` does not delete a `Content-Type` you wrote**: these two formats have no
  fixed Content-Type (`form-data`’s boundary is generated by the browser), so the platform leaves it alone.
- **The format entry is on the right side of the tab bar (brush icon)**: it applies to the **current tab** (Headers, Body’s raw).
  If the content is valid JSON, one click turns it into two-space indentation; if it is not valid JSON the button is greyed out (hover for an explanation).
- **The three tabs (Params / Headers / Body) and the Body’s four formats have a fixed height**:
  the card does not jump when switching, and each scrolls internally when content grows.

### 9.3 The two icons on the response meta line (response-meta-icons)

After “Send test request” returns, there are two icon buttons to the right of the status-code line (hover for an explanation):

| Icon | Action |
|---|---|
| Paper plane | **Jump to the template matched this time**: not only jumps to the API, it also selects the response template that actually matched (the address bar carries `?exampleId=`) |
| Trash can | Clears this result |

Previously “jump to the matched API” only reached the API and you had to find the template yourself; now it is one step.

For multi-protocol debugging (GraphQL / SSE / WebSocket / gRPC), see Chapter 24 (multi-protocol).

---

## 10. Call logs (log-rules)

The left rail’s “Call logs” opens the project call log list.

Filter conditions sit in one adaptive bar, wrapping by column, and **“Query / Reset / Expand” are pinned on their own line at the bottom**,
never squeezed to the right of a condition row:

- **Shown by default**: match (dropdown: All / Matched / Missed) / API / path
- **Shown after clicking “Expand”**: status / method / API ID / template

“Path” is a substring match; entering `/orders` filters out all calls whose path contains that fragment.

> If the link carries collapsed-section conditions (e.g. `?status=404`), the page expands “Expand” automatically,
> so conditions never take effect invisibly and make the list look empty for no reason.

List fields:
- **Method / path / API / status code / duration**
- **Whether it matched**: shows “Matched” (green) when there is an API ID, “Missed” (orange) when there is not
- **Matched response template**: the matched template ID + name (empty when unmatched)
- **API ID**: the matched API ID (empty when unmatched)
- **Template ID**: the matched response template ID (empty when unmatched)
- **client_ip**: the request source IP (affected by `X-Forwarded-For`)

> The API ID is on the API detail page, left of the method selector, as a blue label. The template ID is next to the title of each response template card, as an orange label.
> Filter by API ID or template ID in the log list to quickly locate the call records of an API or a response.

> Unmatched requests (404) also record response headers and response body, viewable in the detail drawer.

> When the path contains control characters such as CR/LF, the platform returns 400 `invalid_path` before routing,
> and records a call log with `matched_rule=route_reject` (the path is stored per the masking rules),
> instead of silently bypassing the audit because Starlette’s router does not match.

> The request body, response body, and “raw JSON” in the detail drawer are all code boxes with line numbers and folding, see §7.10.

> **“Match diagnosis” for 406**: when the API matched but no response template’s conditions
> were satisfied, the detail drawer shows a “Match diagnosis” section under “Basic Info”,
> listing **exactly which condition failed** per template: a missing request header / query
> parameter / body field / path parameter, which operator the value does not satisfy, an
> undefined variable (by name), or “all match conditions are disabled and it is not the
> default template”. The diagnosis records only key names and failure kinds — **never the
> expected or actual value** (those may be secrets or credentials); compare the “Request”
> tab with the template’s match conditions when you need the values.
> The same conclusion is returned in the 406 body’s `mismatches` field (without template
> names or values); the top-level `reason` is `conditions_failed` (see `mismatches`) or
> `no_response_templates` (the API has no templates at all). Templates skipped for having
> no effective conditions are marked separately in the log detail, and
> `mismatches_truncated` means only the first few conditions were listed. “Ask AI” in the
> log detail and the assistant’s call-log diagnosis state this concrete reason instead of
> only repeating “no template matched”.

> **“Match diagnosis” for 404**: `not_found_api` also records a concrete reason in the log
> detail, and the response body’s new `reason` field distinguishes five cases:
> `project_not_found` (the project code in the URL does not exist), `method_not_matched`
> (the path matches but the request method does not; `allowed_methods` lists the methods
> configured for that path), `path_not_matched` (no API in the project matches the path),
> `path_match_failed` (the path is configured but the matcher did not select it —
> usually a path regex or the candidate limit; check the server log), and
> `path_not_evaluated` (a regex path, adjacent placeholders, or a truncated candidate set
> means the path cannot be confirmed online — check the API’s path configuration instead
> of assuming the path is wrong). Asking the assistant likewise states whether the project
> code, the method, or the path is wrong instead of only repeating “API not found”.

> The drawer also has a “Steps” tab: it appears only when the API has pre/post steps. It groups each step by pre/post
> and lists the operation name, actual duration, **the timeout in milliseconds that actually took effect**, status and failure reason,
> plus captured variables (values are recorded masked only). This is the entry point for debugging “why did the step fail, why is the variable empty”;
> configuration is described in “Pre-steps”, “Post-steps”, and “Per-step timeout” above.

### 10.1 Asset responses (read the summary, click “View image”) (log-asset-responses)

When the response template uses the “Asset” format, the mock endpoint is **public and unauthenticated**,
and the log table does not store the image body (otherwise logs would be blown up by images). The log records a one-line summary:

- Byte form: `image/png · 41B · sha256:1c8fba2b`
- Redirect form (URL-type asset): `302 → https://cdn.example.com/a.png?access_token=***`
  (the secret in the address is **always masked**; the actual redirect still uses the original address, masking happens only on the log side)

In the “Response” tab of the log detail, above this summary line there is a “View image” button; clicking it fetches the **current** content:

- ⚠️ **What it shows is the response template’s current content, not a snapshot from when this log entry happened.**
  Logs do not store image bodies, so opening a historical log shows “the image as it is now”. The UI states this explicitly.
- If the content was changed afterwards (asset replaced, image swapped), the fingerprint in the summary will not match the current content,
  and the UI shows “**The image has changed (this is the current version)**” — it does not pretend that what you see is a historical snapshot.
- **The three cases are distinguishable in the UI**, never collapsed into “silence means consistent”:
  - Consistent → **no notice at all** (no warning means it was checked)
  - Inconsistent → “The image has changed (this is the current version)”
  - **Cannot check** → a line “Cannot verify whether it changed (…)”, where the parentheses give **the specific reason this check failed**;
    each of the four causes has its own text, not one vague “not supported”:
    - “Fingerprint computation is not supported in the current environment” — browsers only allow computing fingerprints in a secure context,
      i.e. HTTPS or localhost. The default deployment in `DEPLOY.md` is `http://server-ip`,
      which is **neither**, so this notice **is the normal case** under the default deployment, not an edge case.
      Clicking “Continue” on a self-signed certificate does not count either; the behavior is exactly the same.
    - “This log has no fingerprint to compare” — this log entry is not a byte-form summary line
    - “The fingerprint format in the log is invalid” — the summary was corrupted, or is not exactly 8 hex digits
    - “The current content’s fingerprint is invalid”
    The UI never claims “unchanged” when it cannot verify.
- URL-type assets open the redirect address and do not render an image (the platform does not fetch it, and fingerprints are not compared here).
- When the log is not linked to a response template (e.g. the template was deleted), the button is greyed out with an explanation;
  when the owning project cannot be determined, the explanation names “project” rather than “template” — the two point to different troubleshooting directions.

> Select “Missed” in the “Match” dropdown to quickly filter all logs that matched no API.

> Detail drawer “Basic info → Match type”: besides exact / template / contains / regex,
> `pre_steps_failed` shows “Pre-steps failed”, `post_steps_failed` shows “Post-steps failed”,
> `render_failed` shows “Template rendering failed”.

### 10.2 Call statistics and /metrics (call-stats-metrics)

The “Call statistics” item in the sidebar aggregates call logs into actionable metrics, for the last 1 hour / 24 hours / 7 days / 30 days:

- **Total requests / average QPS / 5xx error rate / P50·P95·P99 latency / unmatched count**
- **Request trend**: bars by hour or by day (ranges > 48 hours switch to daily automatically), hover to see total, 5xx, unmatched
- **Status code distribution**, **Unmatched paths Top 10** (directly maps to “which mocks are still missing”)

Statistics are read-only and isolated per project; the range is at most 90 days. Data is aggregated directly from `request_logs` by `created_at`,
with no extra summary table, avoiding a second copy that needs to be kept in sync.

**Prometheus scraping**: `GET /metrics` (not under `/api/v1`). For security it is **fail-closed** by default:
without `SIMMOCK_METRICS_TOKEN` it returns 404; when set, it requires
`Authorization: Bearer <token>`. Metrics keep only low-cardinality labels (status classes, pool names)
and are not labeled by project/path, to avoid time-series explosion; for the project dimension use the statistics page above.

```bash
curl -H "Authorization: Bearer $SIMMOCK_METRICS_TOKEN" http://localhost:8000/metrics
```

It includes `simmock_up`, `simmock_db_up`, `simmock_http_requests_total{status="2xx"}`,
`simmock_mock_requests_total`, `simmock_log_queue_size/dropped_total/flushed_total`,
`simmock_render_pending{pool}`, `simmock_render_workers{pool}`,
`simmock_render_processes`, and more.

### 10.3 Cleanup (log-cleanup)

Viewing call logs only requires project membership; cleanup requires the project owner (admins can clean directly). **Visitors of public
projects can only read APIs/templates, not call logs** — logs contain the caller’s request headers, query string, and body, so they are open only to project members
(including viewers); platform admins can view across projects.

Click the “Cleanup” dropdown at the top; there are four options:

- **Clean up expired logs (by retention period)**: deletes only logs beyond the retention period. The retention period is in Project settings → Advanced → Log retention
  (enter days directly, range 1–3650; **new projects default to 30 days**; checking “Keep forever” removes the upper limit).
  When no retention period is set (keep forever), clicking this prompts you to configure one first.
  The platform cleans up in batches by retention period every day; this button runs it immediately.
- **Clean up current filter**: deletes only logs matching the current filter, with a second confirmation
- **Delete selected**: deletes only the rows checked in the table, with a second confirmation
- **Clear all logs**: ⚠️ dangerous; with no filter and no selection it clears all call logs of the project, irreversible, with a second confirmation

---

## 11. Common errors (troubleshooting)

| Symptom | Cause | Fix |
|------|------|------|
| Returns 404 `not_found_api` | wrong project_code, URL missing the `/mock/` prefix, method mismatch, path matching no API | The body’s `reason` distinguishes `project_not_found` / `method_not_matched` (with `allowed_methods`) / `path_not_matched` / `path_match_failed` / `path_not_evaluated` (regex, adjacent placeholders, or a truncated candidate set — cannot be confirmed online); the log detail’s “Match diagnosis” and Ask AI state the same, and `suggestions` lists the closest APIs |
| Returns 406 `not_matched` | **the API matched**, but it has no usable response template (all conditional templates fail and the default template — the explicit default, or the smallest-ID template when there is none — also has unsatisfied conditions; or the API has no templates) | The body’s top-level `reason` (`conditions_failed` / `no_response_templates`), its `mismatches`, and the log detail’s “Match diagnosis” name the failing condition (missing header / query / body field, or an undefined variable); `mismatches_truncated` means only the first few were listed; relax that condition, or add an unconditional default template (without a default the smallest-ID template is the fallback, but it still must satisfy its conditions if it has any) |
| Returns 500 `template_render_failed` | a template expression threw (undefined variable, wrong function arguments, JSON syntax error, etc.) | Check the error/path fields in the detail drawer; verify the expression in “Function library” |
| Returns 500 `pre_steps_failed` | a data bank pre-step failed (referenced operation missing, datasource unreachable, SQL rejected by the read-only gate) | Check message in the detail drawer; test-run the corresponding operation in “Data bank” |
| Returns 500 `post_steps_failed` | a data bank post-step failed (an operation executed after the response rendered successfully threw) | Click “View call log” on the failure banner in Try It; check message in the detail drawer |
| Returns 500 `pre_steps_failed`/`post_steps_failed` with `code` = `internal_error` | the step executor itself threw an unexpected exception (datasource driver bug, database down), not a misconfigured operation | Test-run the corresponding operation in “Data bank” to locate it; if it still reproduces, check “Step execution exception” in the server log |
| Content-Type is `application/json` but the body errors | the template body is not valid JSON | Run the “Validate” button above the editor once |
| Try It simulates a hit on A, a real request hits B | differences in request header case or query encoding | Try It and the real request must be strictly identical |
| After choosing “200 rows/page” at the bottom right of the list the table does not grow | the total is fewer than 200 rows anyway (the pager shows an “upper limit”, not the actual count) | Look at “N total”: when N is less than the selected tier, the table has N rows, which is normal |
| A toast says “Parameter must not be greater than: xxx (N)” / “Missing required parameter: xxx” | request parameter out of range or missing (page number, page size, time format, boolean, etc.) | The message names the parameter: xxx is the field name, N is the allowed upper/lower bound. Adjust the request accordingly |
| A toast says “Invalid parameter: xxx” but you cannot see what is wrong | validation is finer-grained than the message (value domain, format, length, etc.) | Check against the requirements of field xxx; the corresponding feature chapter of the “User manual” documents the fields |

---

## 12. Selection priority (priority)

**Template selection (response template)** — election rules when one API has several templates:

1. Eligibility: **a template that declares no conditions and is not default never matches**. Be careful with cloned copies:
   they take effect only after you change the conditions. A default with all conditions empty is a pure fallback and stays in the running. It has the lowest precision and naturally ranks last.
   **When there is no explicit default, the template with the smallest ID counts as the default**, with exactly the same eligibility and ranking rules.
2. All candidates (including default) are ranked by **condition precision**. Compare the total number of conditions first, then the number of strong constraints
   (equalTo, matches), and finally total value length. Longer values are more specific. With input `JX`,
   a template with contains "JX" beats one with contains "X" and is no longer shadowed by the `X` ranked ahead.
3. When precision ties, **non-default beats default** (a virtual default counts as default too),
   then **drag order** (the earlier one), then earlier creation time.
4. Nothing matched → 406 `not_matched` (when no template, default included, satisfies the conditions —
   i.e. all conditional templates fail and the smallest-ID fallback also has unsatisfied conditions, or the API has no templates)

**API selection** — match types have built-in weights:

- `exact` > `template` > `contains` > `regex`. At equal weight the higher priority wins,
  then more parameters, longer expression, longer path, and finally earlier creation time.

---

## 13. SSRF and security (safety)

The platform makes server-side outbound requests on your behalf (template functions, pre/post steps, the data bank, AI services and proxies, upstream fallback, S3 object storage). All of them go through **SSRF protection** governed by a single three-step policy:

1. **Denylist rejects first (`outbound_denylist`)**: always active (even when internal outbound access is off), checked against both public and internal targets; matches reject immediately, overriding the allowlist and default public allow.
2. **Public addresses pass by default**: targets whose resolved records are all public IPs (and not denylisted) pass.
3. **Internal/reserved addresses require both switch and allowlist (`outbound_allow_private` + `outbound_allowlist`)**: internal, loopback (`127.0.0.1` / `::1`), link-local and cloud metadata addresses require **“Allow outbound access to internal addresses” ON AND an allowlist match**. An empty allowlist lets no internal target through.

**Rule syntax**: entries accept IP (IPv4/IPv6), CIDR, or domain name with optional `:port` (e.g. `127.0.0.1:3425`, `192.168.1.0/24`, `[::1]:8080`); `/0` wildcards (`0.0.0.0/0`, `::/0`) are rejected. Hostnames resolve all A/AAAA records via `getaddrinfo` and pin the validated IP to prevent DNS rebinding; redirects are not followed and `trust_env=False` prevents implicit proxy bypass.

### 13.1 Unified coverage and configuration (unified-outbound-coverage)

Settings → “Outbound security” controls all five categories (six outbound paths) through the single switch and lists above:

- **HTTP outbound (`http_*` templates / HTTP steps)**;
- **Data sources (MySQL / PostgreSQL / Redis)**;
- **AI outbound (both system and personal AI configs, plus AI proxies)** — note: non-admin users still cannot configure a personal proxy URL and always use the global proxy setting;
- **Project-level fallback passthrough** (governed directly by the global policy with no redundant per-project toggle);
- **S3 / MinIO object storage requests**.

UI visibility: while the master switch is off, the “Outbound allowlist” row is hidden (the allowlist has no effect and nothing to manage); when turned on, the row appears with a “Manage” button. The “Outbound denylist” row is always visible because it applies to public targets as well.

Environment-variable fallback: `SIMMOCK_OUTBOUND_ALLOW_PRIVATE` / `SIMMOCK_OUTBOUND_ALLOWLIST` / `SIMMOCK_OUTBOUND_DENYLIST` (values saved in the database take precedence).

### 13.2 SQLite local file path restriction (sqlite-local-path)

A SQLite datasource’s `database_name` is a local file path on the server. On the server, **leaving this empty disables file-backed SQLite by default** (only `:memory:` is permitted). To enable file-backed SQLite, set “SQLite data directory” under Settings → “Outbound security” to an existing absolute directory; SQLite files must resolve inside that directory (with symlink-escape rejection) or execution is refused.

### 13.3 Asset-library external links (asset-external-links)

The asset library’s **external links do not go through any of the gates above**: the platform server never requests that address (the response is only a 302 redirect; the browser fetches the bytes), so it is neither in the SSRF check nor an SSRF surface — which is exactly why internal addresses are allowed to be stored. The risk boundary is “only project members can create such assets”, see §7.13.

### 13.4 SQL security boundaries and Mock write-step dual gate (sql-safety-and-mock-write-gate)

- **SQL security boundaries**: both read-only queries and self-built datasource write operations block system databases/catalogs (`mysql.*`, `information_schema.*`, `performance_schema.*`, `sys.*`, `pg_catalog.*`, `pg_settings`/`pg_roles`/`pg_shadow`, `sqlite_master`/`sqlite_schema`/`pragma_*`), system variables (MySQL `@@...`), dangerous file/config functions (`pg_read_file`, `current_setting`, `readfile`, `load_extension`, `dblink`, etc.), and `COPY` at the lexical gate. MySQL and SQLite reject explicit cross-database access, while PostgreSQL allows same-database business schemas. AI SQL generation inspects schema metadata via a fixed internal read-only channel.
- **Mock write-step dual gate**: `mock_allow_write_steps` (“Allow mock steps to execute database writes”) defaults to off; when enabled, `/mock/...` write steps still require a `write`-scoped project API Token or project writer JWT via `X-Mock-Token` or `Authorization: Bearer` (with `X-Mock-Token` redacted in call logs).

---

## 14. Complete example (full-example)

A comprehensive example: VIP-based branching + a random order list + a trace header.

```json
{
  "$set": {
    "vip": "${request.headers['X-Vip'] == 'true'}",
    "n":   "${random_int(2, 4)}"
  },
  "trace_id": "${request.headers['X-Trace-Id']}",
  "tier":     "${'vip' if vip else 'normal'}",
  "orders": [
    "${repeat(n)}",
    {
      "id":     "${uuid_short()}",
      "amount": "${random_float(10, 999, 2)}",
      "who":    "${faker.name()}",
      "at":     "${now_iso()}"
    }
  ]
}
```

Pair it with the response header `X-Handled-By: simmock`. Open the “Try It” drawer, add `X-Vip: true`, and
watch `tier` change from `normal` to `vip`.

---

## 15. Project management (projects)

The project list page is titled "Projects", with the subtitle "Manage the mock projects you can access".

### 15.1 Create a project (create-project)

Click "New Project". Fields:

- **Code**: letters, digits and `-_`, 3–50 characters, e.g. `demo`. Unique platform-wide; a conflict returns `CONFLICT`. Cannot be changed after creation.
- **Name**: display name of the project
- **Description**: optional
- **Visibility**: public / private toggle

Clicking "Create" makes you the owner of the project. Any signed-in user can create one.

### 15.2 List and actions (project-list)

Scope (the “Scope” dropdown in the query bar): All / Created by me / Joined / Public. Keyword does a fuzzy match on code and name. Changes take effect after clicking “Search” (or pressing Enter); “Reset” restores the default filters and reloads, and the action bar shows the total count.

Table columns: Code / Name / Visibility (public/private) / Description / Actions.

- "Workbench" is always shown and open to everyone (public projects are readable once signed in, but not writable)
- "Settings" and "Delete" are visible only to the owner (or an administrator)
- Delete → second confirmation "Delete this project? This cannot be undone" → ⚠️ dangerous: directories, APIs and response templates under it are deleted by explicit cascade and cannot be recovered

### 15.3 Project settings (project-settings)

Open it from the left rail’s “Project settings”. There are six tabs: Basic info / Advanced / Members / Change history / API tokens / Datasources.
Passers-by do not see “Project settings” in the sidebar; opening it via a direct link is read-only.

**Basic info**: code (disabled, cannot be changed) / name / description / visibility toggle.
“Save” submits name, description and visibility; the code cannot be changed after creation.

**Advanced**:

- **Fake-data language**: the default Faker locale. The dropdown searches by code, Chinese name, English name or native name;
  labels follow the UI language.
- **Log retention**: type the number of days directly (any value from 1 to 3650, not limited to fixed presets); ticking “Keep forever” removes the cap.
  New projects default to 30 days. An existing project previously set to “Keep forever” still shows that when the settings page opens,
  and must be switched to a day count manually. Once the platform is up, expired logs are purged daily in batches by retention period
  (every 24 hours by default, 5000 records per batch, adjustable in system settings); “Delete expired logs” on the logs page can still run
  a manual purge immediately. A purge deletes only logs **older than the retention period** and leaves unexpired data untouched.
  The log table is partitioned by month (2025-01 to 2028-12 plus a pmax catch-all), so queries with a `created_at` range scan only the relevant months;
  changing partitions or running a whole-month `DROP PARTITION` needs a database maintenance window, and the platform never drops a whole month
  automatically (retention differs per project, and a whole-month drop would delete data belonging to projects with longer retention).
- **Global response headers**: project-level default response headers for every template; a template header of the same name overrides it, see §6.
  When an ordinary member imports a project package, these headers are not overwritten (the import summary shows a warning);
  only the project owner or a project administrator can change them.
- **Upstream fallback**: when enabled, requests that match no API are forwarded to the upstream address, governed by the unified policy under Settings → “Outbound security”; configure the timeout in seconds (1–30s). The proxy strips sensitive forwarding headers (`Authorization`, `Proxy-Authorization`, `Cookie`, `X-Mock-Token`), disables auto-redirects, and enforces a 5-hop passthrough loop limit. Whether misses are recorded is controlled by the “Record misses” toggle, see §4.5.
- **CORS origins**: one full origin per line (e.g. `https://app.example.com`, `http://localhost:3000`),
  applies only to public `/mock/*` endpoints; leave it empty to disable. Browser preflight (OPTIONS) is answered by the platform with 204,
  **is not written to the call log and does not take part in API matching**; normal responses automatically add `Access-Control-Allow-Origin` and
  `Access-Control-Expose-Headers` (exposing the X-Mock-* debug headers). `*` is not supported: mock endpoints are public and unauthenticated,
  so a wildcard origin would expose responses to any site. CORS affects browser reads only and does not change mock matching or authorization semantics.
- **Enable / public & delete project**: the danger zone. Changing `is_public` or `is_disabled` is restricted to the project Owner or a platform super administrator; disabled projects are inaccessible and non-member access to private projects consistently returns `404`. Deletion cascades to APIs, templates, tokens and cleans up associated asset/comment storage objects; an encrypted snapshot goes to the audit log, from which an administrator can restore the project (see §18.4).

**Datasources**: the list shows two source kinds, **System** and **Project**. A system data source is created by an administrator
as a system preset and granted to the project; it appears here automatically after the grant. Its connection settings and password
are hosted by the preset, so the project side is read-only: you can enable or disable it, test the connection and set it as default.
A project data source is created by the project and can be added, edited or deleted; the create/edit dialog no longer offers a system preset.
There is also a default data source. A project source's password is written once; to change it, use “Copy”.

System data sources cannot be renamed, edited or deleted (the backend rejects it). To change one, ask an administrator to edit the
preset; to remove it, ask them to revoke the grant in system settings.

When someone without project-settings permission opens the page via a direct link (ordinary members, viewers, passers-by), a banner reads "Only the project owner or a project administrator can edit — you have read-only access", and the save button is hidden.
Only the project owner and project administrators can save and delete; platform administrators go through a bypass.

### 15.4 API tokens (project-tokens)

“Project settings → API tokens” manages the project tokens used by CI service accounts. Only the project owner, project administrators and platform administrators can see this tab;
everyone else does not see it.

- **Create**: name (1–100 characters), scope and expiry. Scope is either “Read-only (export)” = `read`
  or “Read-write (import)” = `write` (which includes read). Expiry can be 30 / 90 / 365 days or “Never expires”;
  the API accepts any value from 1 to 3650 days.
- **The plaintext is shown once**: after creation the page shows the full `smp_`-prefixed token; click “Copy” to save it.
  Once the notice is closed it cannot be viewed again; only a SHA-256 digest is stored.
- **Status**: the list shows name / scope / expiry / status (active, revoked). An expired token stops working automatically.
- **Revoke**: “Revoke” asks for confirmation and takes effect immediately; a CI job using it fails at once. Revocation is a soft delete, so the record remains.
- **Scope**: a token belongs to this project only and is deleted with the project. `read` covers export and lint; `write` covers import, see §22.

## 16. Members and permissions (members)

### 16.1 Role model (role-model)

There are six kinds of roles: owner, project admin, member, viewer, passer-by and platform administrator. The member tier itself covers three kinds — writable members, read-only viewers and project admins who can manage members. The owner is the project creator or the person ownership was transferred to; the platform administrator is a global role:

| Role | Meaning | Notes |
|------|------|------|
| Owner | Project creator or the person ownership was transferred to | Exactly one; full permissions — can change settings, manage members and delete the project. The owner does not take a member slot and is listed for display purposes |
| Project admin | Someone added by the owner or a project admin and set to admin | Can read and write APIs/templates, can manage members (add, change role, remove); cannot transfer ownership or delete the project; cannot demote the owner |
| Member | Someone added by the owner or a project admin | Can read and write APIs/templates; cannot manage members, change settings or delete the project. A single add creates a member by default |
| Viewer | A read-only member that was added | Read only: can view, open the workbench, try calls and export; write operations (import, saving templates) are rejected; can be switched back to member at any time |
| Passer-by | A signed-in user of a public project (not joined) | Read only, same scope as a viewer; write operations are rejected |
| Platform administrator | Global administrator | Owns user management; automatically has owner permissions on every project; sees all projects on the audit log page |

Permissions in short: members and viewers can both read a project, and public projects are readable once signed in. Only the owner, project admins and members can write APIs and templates; viewers cannot write.
Changing settings and managing members is up to the owner or project admins; deleting the project, transferring ownership and clearing logs are owner-only.

### 16.2 Add members (add-member)

Project settings → Members tab: the toolbar has two buttons — "Add member" (opens the picker dialog) and "Transfer owner" (see 16.3). Only the owner or a project admin can act; everyone else is read-only.

"Add member" dialog: search by username or nickname at the top (server-side fuzzy match); the list shows only users who are **not yet in** this project —
the owner and existing members never appear as candidates. Tick one or more people (select-all applies to the current results); the footer shows "Selected: N",
and "Add N" submits them in one go. Up to 50 per run, with success or failure reported per user; partial failures stay visible in the dialog.
New members always get the plain member role; the owner and existing members are never added twice.

### 16.3 Remove and transfer (remove-transfer)

Table columns: Username / Nickname / Role (owner/project admin/member/viewer) / Joined at / Actions.

- Bulk removal: the toolbar above the list shows "Members: N / Selected: N / Clear / Remove selected". Click the selected count to open
  the list of selected members and unselect any of them individually (this only unticks the row; it does not remove the member). Tick member rows and click "Remove selected";
  the confirmation reads "Remove the selected members (N)? This cannot be undone." The owner row cannot be ticked; the backend validates each row and skips
  rows that are no longer members or are the owner, reporting them. Single-row removal remains available through the row's "Remove" button.
- Member row: "Make owner" transfers ownership directly, with the confirmation "Transfer ownership to someone? The current owner becomes a member."
  The same row also has "Make viewer / Make member / Make admin / Remove admin" role switches (second confirmation) and a "Remove" button,
  with the removal confirmation "Remove member <name>?"
- Owner row: "Make member" steps down voluntarily. The dialog is titled "Make member"; pick a successor from the "Choose a successor" dropdown
  and you automatically become a member. The button is disabled when no other member can take over. The owner row has no remove button.
- Toolbar "Transfer owner": transfer by naming a username directly; non-members are added first, in one step.

These buttons are available only to the owner or a project admin; transferring ownership remains owner-only. After a transfer the previous owner becomes a plain member, and a project always has exactly one owner.

## 17. Import and export (port)

Entry point: "More → Export / Import" in the workbench, visible to the owner and members only (viewers have no such entry). The manual is in the global left-hand menu.

Both the platform-native JSON format and OpenAPI 3 are supported for import and export. Native JSON imports resolve path conflicts with three strategies — rename, skip and overwrite
(switchable in the import preview dialog; rename on import is the default). OpenAPI imports handle conflicts by renaming.
Only native JSON and OpenAPI 3 are supported for now; convert Postman collections to OpenAPI before importing.

### 17.1 Export (export)

Click "Export" → the backend builds the package → the browser downloads `simmock-{project-code}-{date-time}.json`, and the button is disabled while exporting.

The package is a whitelist and contains no internal ids. It carries the project code, name, description and global headers, plus a directory array and an API array.
The API array carries the directory path, method, path, match type, priority, name, description, ordering and all response templates.
The package carries a version marker, and packages exported by older versions still import. Export needs only member permission; on public projects viewers can export.

For a standard OpenAPI document, use `GET /api/v1/projects/{id}/openapi.json` (or the CLI `openapi export`,
see §22); the export places match conditions, delays and template bodies in `x-mock-*` extensions, so standard tools can open it directly.

### 17.2 Import (import)

Click "Import" → pick a `.json` file → the frontend validates the version first → the "Import Preview" dialog opens (N new, N conflicts) → confirm to upload.
A toast reports the result: N directories, N APIs, N renamed/skipped/overwritten and N templates. The directory tree on the left refreshes automatically.
The button is disabled during import; picking the same file again re-triggers it.

Conflict handling (switchable in the import preview dialog; rename on import is the default):

- Rename on import: append `-copy`, `-copy-2` and so on to the conflicting API path
- Skip conflicts: conflicting entries are not imported
- Overwrite existing APIs: delete the existing API and all its templates, then rebuild it from the package

Directories are reused level by level following `/a/b`, created when missing — empty directories are created too.
APIs are matched for conflicts by method + path. Response templates are copied in full, the default fallback flag is preserved, and the per-template display mode
(`inline` inlined / `attachment` attachment) round-trips with the package, so it never silently falls back after import.
Single transaction: any failure rolls everything back, leaving no half-written data

For compatibility with old packages, import does **not** apply the 1MB body / 256KB response-header save-size gate (old packages may
already exceed it); but editing the body or response headers of such oversized templates after import is still bound by the save limit. During import
the platform scans templates for upstream references; if a template is pathological (e.g. many unclosed `${`) so the scan cannot complete,
the whole package returns 400 and rolls back — an incomplete reference column is never written.

Import requires member write permission; viewers on public projects are rejected. The package limit is 10MB (measured as UTF-8 bytes after
re-serializing the package's JSON, so CJK text and escapes are not undercounted) and at most 2000 APIs per run; exceeding either is rejected
(the frontend blocks 10MB outright; the backend enforces both). Split the package and import again.

## 18. Audit log and change history (audit)

### 18.1 Call log vs audit log (call-vs-audit)

| Aspect | Call log | Audit log |
|------|----------|----------|
| Answers | Why a request matched or did not match | Who changed which configuration, and when |
| Contents | Method/path/request and response bodies/status code/latency/matched rule | Action/resource/actor/before and after snapshots |
| Entry point | “Call logs” in the left rail | “Audit log” in the left rail + “Change history” in project settings |
| Cleanup | Can be cleaned (owner) | Only administrators can clean expired records; project-deletion and member-deletion records are kept forever |

### 18.2 What is recorded (audit-fields)

Actions include `create`, `update`, and `delete` (namespaced by resource such as `api.update`, `environment.delete`). A template rollback records `example.rollback`; an audit restore records `{resource}.restore`.
Resources include `project`, `api`, `example`, `directory`, `environment`, and member. A member transfer records `project.update`.

Write points: project create, update, delete. API create, update, delete. Response template create, update, delete, rollback. Directory create, update, delete. Environment create, update, delete. Member add, remove, transfer.
They commit in the same transaction as the business write — either both persist or neither does.

Fields: a snapshot of the actor's username, which survives account deletion. A snapshot of the resource name. Before and after JSON snapshots (`snapshot_before` / `snapshot_after`) — none before a create, none after a delete.
Environment snapshots store only sanitized non-secret variables and the list of secret variable names (`secret_keys`); **secret values and ciphertexts are never written into audit logs**.
After a project is deleted the audit entry's project link is nulled but the record itself stays. After a user is deleted the actor link is nulled but the username remains.
Expired records can be cleaned by administrators only; project-deletion and member-deletion records are kept forever.

### 18.3 Who can see it, and how to query (audit-access)

- Per-project audit (project settings → Change history): requires project **Admin+** access (viewers, regular members, and public-project guests are refused). The page filters support resource type (project, API, response template, directory, environment, member, etc.) and action (`create` / `update` / `delete` / `restore` / `rollback`); queries return lightweight metadata summaries by default and lazily fetch full snapshots on row expansion (`?include_snapshots=true` also supported), alongside exact action names (such as `api.update`), time range (`since`/`until`), and metadata keyword filtering.
- Global audit (left rail → Audit log): platform super administrators see all projects (including leftover records of deleted projects). Expired audit logs are automatically purged in batches according to `audit_log_retention_days` (default 90 days) or manually purged via `DELETE /api/audit-logs/expired`.

### 18.4 Restore (audit-restore)

Updates, deletions, rollbacks, and prior restores of APIs (`api`), response templates (`example`), directories (`directory`), environments (`environment`), and projects (`project`) can all be restored when an intact encrypted pre-change snapshot is present; creates (`*.create`), member entries, and legacy `[REDACTED]` rows without raw snapshots cannot be restored.

- **Permissions**: restoring `api`, `example`, `directory`, `environment`, or `project.update` requires a signed-in user with project **Admin+** role (Owner or super administrator required when changing `is_public`/`is_disabled`; project tokens are rejected); global restore endpoints and restoring a deleted project (`project.delete`) are restricted to platform super administrators.
- **Cascades and missing parents**: `api.delete` snapshots capture cascaded response templates so restoring a deleted API also restores its templates; if an API's or directory's original parent directory no longer exists, the resource is restored to the project root with a bilingual warning; restoring a deleted project recreates the base project configuration and emits a warning about cascaded child resources.
- **Environment secret safety**: restoring `environment.update` preserves existing encrypted secret values for keys still declared as secret; restoring `environment.delete` or any secret key that is currently unset emits a bilingual warning reminding you to re-enter the missing secret values in environment settings.
- **Undo a mistaken restore**: every restore writes back the snapshot and records a new `{resource}.restore` entry (with both before and after snapshots for updates), so a mistaken restore can be restored back.

⚠️ **Oversized content never enters snapshots, so that revision cannot be restored** (since 2026-10-08). When a single field exceeds
**256 KiB**, the audit entry records only a "truncated" marker (stating the original size and recording `__truncated_fields__`) and **stores no body** —
otherwise one giant response could blow up the audit table (we have seen a single 15.3 MB record take 96% of the whole table).
Truncated entries cannot be restored; calling restore is refused explicitly with the truncated field names and **never** writes back half the content.
Configuration fields (name, path, status code, match conditions, request headers and so on) are always kept in full and are unaffected.

In the diff view, long before/after text and JSON are also code boxes with line numbers and folding, and the two columns line up by construction. See §7.10.

📌 Note: restoring overwrites the current live configuration — expand the diff and check the version before you act.

## 19. Accounts, sign-in and user management (accounts)

### 19.1 Sign-in (sign-in)

The sign-in page shows the title "Welcome back / Sign in to your SimMock account", account and password fields, and a "Sign in / Signing in" button.

- The background is a canvas starfield with random meteors: stars are scattered across a dark sky and meteors streak in from random
  directions with a random start point, speed and lifetime. Both stars and meteors are clickable and pop up a mock-response joke card.
  When the system enables "reduce motion" the canvas animation stops (switching at runtime also takes effect);
  on narrow screens (≤820px) the sign-in page switches to a single white card.
- "Remember me" is checked by default: it remembers the username and auto-fills it (the plaintext password is not stored) and persists the session, so the next visit skips sign-in.
  After signing out the username is still prefilled.
  "Forgot password?" shows "Forgot your password? Contact the platform administrator to reset it".
- No self-service sign-up: "No account yet? Request one" at the bottom shows "Registration is not open yet — contact an administrator to request an account".
- Failures always show "Incorrect username or password", without saying whether the account or the password is wrong. Wrong input shakes and turns red. Disabled accounts are refused.
  Sign-in is rate-limited; repeated failures in a short window are throttled.
- In development the initial administrator is `admin / admin123`; change the default password in User Management after signing in. Production deployments create the admin with `init-admin` (see the deployment guide) and have no default account.

### 19.2 Profile (profile)

The avatar at the bottom left opens “Personal center”. The page has three tabs:

- **Profile**: avatar (JPG / PNG, up to 2MB, **oversized files are rejected**; a longest edge over 200px is scaled down to 200 proportionally), nickname (up to 100 characters),
  email (up to 255 characters, optional), role; the username is the sign-in account and is read-only.
  “Save changes” submits the nickname and email. “Change password” opens a dialog that requires the old password; on success the current session is seamlessly refreshed with a new token and any other active sessions are immediately invalidated.
- **AI config**: create, edit, delete, test and choose the default personal AI config, see §23.3.
- **Preferences**: UI theme and interface language. Theme changes take effect immediately; your interface language is saved to your account and persists across devices and sign-ins. Users without a saved preference follow their browser language on first sign-in (non-Chinese/non-English browsers fall back to English).

“Sign out” lives in the same avatar menu.

### 19.3 User management (administrators only) (user-admin)

"User management" in the left rail is visible to administrators only. The heading reads "User management / N accounts so far".

Filters: search by username and nickname, a role filter (administrator, regular user), plus a query button, a reset button and "New user".
Batch bar: N selected, clear, bulk reset password, bulk disable, bulk delete.

Table columns: ID, username (your own row carries a "me" tag), nickname, role (administrator, regular user), status (active, disabled),
created at, actions (edit, reset password, disable or enable, delete). You cannot tick yourself.

- New user: username of 1–50 characters (length is the only check). Nickname is required (1–100 characters) and is shown in comments and audit logs.
  The initial password is 8–128 characters with upper case, lower case and digits, and no spaces. The administrator toggle notes that it grants user-management permissions.
- Reset password: an administrator sets a new password plus confirmation, no old password needed; resetting a user's password (single or bulk) immediately invalidates all of their existing sessions and requires signing in again with the new password
- Edit: the username is disabled and cannot be changed; only nickname and role can change. It shows "You cannot remove your own administrator permissions".
- Disable and delete protection: you cannot disable or delete the account you are signed in with. An administrator must first be set to a regular user before they can be disabled or deleted.
  - Disable confirmation "Disable this user? They will not be able to sign in". Note: a disabled user loses sign-in immediately.
  - Delete confirmation "Delete this user? Their projects are kept and transferred to you". Dangerous: deleting a user does not delete their projects — those transfer to the actor,
    their memberships are removed, and audit actors are nulled while the records remain.

## 20. Grants (auth)

AI configuration has two levels: **system configs** (maintained by administrators, with a system-managed key) and **personal configs**
(each user's own, with a key that belongs only to them). A datasource preset is a **system-hosted credential template**: the password is stored encrypted on the preset row, every API
reports only whether one is configured, and it is never echoed back. When creating or editing a preset, the password is **required
for MySQL / PostgreSQL** (optional for Redis, none for SQLite); when editing an existing preset, leaving it blank keeps the stored password.
Granting a preset to a project materializes a read-only
system data source there — it is directly usable by project members, who never enter the password themselves.

A system config's key is written once, never echoed back, and can be rotated or cleared at any time; the "Hosted Key" column shows
Configured or Not configured. An administrator decides who may use it in one of two ways: mark it "default for all", or grant users
one by one from the "N users" button on the AI config card, which opens that config's personal-grant dialog. **There are no
project-level AI grants**: a grant follows the person, and a project is only a filter for candidate users.

### 20.1 System configs (administrators only) (system-configs)

- **Entry and fields**: System settings → AI config. Address, model, protocol, key, default timeout (`5–600` seconds, default `180` seconds), token budget, context window, and default outbound proxy are maintained here.
  The address is used exactly as entered: include the version segment, e.g. `https://api.example.com/v1`; a bare domain no longer gets a version segment appended.
  The protocol must match the address: pick Anthropic when the address contains …/anthropic, otherwise OpenAI chat.
  "Token Budget" caps output tokens per reply (empty = unlimited), whereas "Context Window" sets the model's input context limit (empty = default `128,000` tokens, range `4,096–2,000,000`); when an active template or assembled prompt exceeds it, the assistant stops with an explicit prompt instead of silently truncating.
- **Default for all**: when on, every regular user can use it without an individual grant; when off, only granted users remain.
- **Per-person grants**: click the "N users" button on a system config card to open that config's personal-grant dialog (the config is fixed
  by the card and cannot be switched there), search by username / nickname, and optionally filter by project
  (the project filter only narrows candidates to that project's members plus its owner — **joining a project never grants access automatically**),
  then grant or revoke one by one or in bulk. New project members do not gain access automatically, and leaving a project does not revoke it.
  While "default for all" is on, the button is disabled but stays in place; turn it off to grant individuals again.
- **Administrators are implicitly allowed**: a system administrator can use every system config without a grant.
- **Conditions**: the system config must be enabled and its key decryptable. Disabling affects only new resolutions (new conversations, new sends);
  in-flight generation is unaffected. Deleting a system config revokes its personal grants and clears default pointers.
- **Regular-user boundary**: a personal config may use public addresses only and **cannot set a personal outbound proxy**
  (leave it empty to use the global proxy). A system config's proxy is set by an administrator, and saving, updating and connectivity
  testing all pass the SSRF gate.
- **Audit**: granting and revoking a personal grant records `ai_user_grant` in the **global audit log** (not attached to a project).
- **Key source**: only the key hosted on the system config row is used; the environment-variable fallback has been removed.

### 20.2 Personal configs (all users) (personal-configs)

- **Entry**: Personal center → AI config. This belongs only to you: create, edit, delete and default-model changes affect your account only,
  and system administrators cannot see your personal configs or keys.
- **Fields**: API address, key, model, protocol, probe mode, vision support, timeout (`5–600` seconds, default `180` seconds), token budget, context window (empty defaults to `128,000` tokens, range `4,096–2,000,000`, prompts clearly on overflow instead of silently truncating), and proxy (administrators only).
  Price fields are no longer shown; prices already stored on a config keep feeding cost reporting.
- **Resolution order**: request-level override > the config pinned by the conversation (a dead pin is an error, not a silent switch) >
  the user's explicit default (a personal config, or a granted system config) > the newest enabled personal config >
  an accessible system default config > the newest accessible system config > none.
  AI actions inside a project no longer prefer a “project config” — project-level configs have been removed.
- **Granted system configurations (you can switch them on/off)**: under Personal center → AI config, personal configs and the
system configurations granted to you by an administrator (or opened to everyone with “default for all”) share one list.
System rows carry a “System” tag and your own rows a “Personal” tag. A system row shows the name, model and whether the
key is ready; it cannot be edited or deleted, but you can enable or disable it for yourself. Disabling affects only your
account (the config disappears from the model picker and resolution chain, and your default is cleared if it pointed there);
enabling it again restores it, without changing the administrator's switch or other users. You can set one as your personal
default, and it then takes precedence over your own personal configs. If a system config is disabled by an administrator,
revoked or deleted, your default falls back to a personal config or another usable system config instead of continuing to
call an unusable one.
- **When nothing is configured**: the panel says "No AI configuration is available yet — add or enable one under Personal center → AI settings".

### 20.3 Datasource personal grants (system data sources, administrators only) (datasource-personal-grants)

A system data source passes two gates before it runs: **is the project allowed to use this preset**, and **does anyone have the right to change this project's configuration**.
The two gates govern different things and apply at different points.

- **Project level (project grant + preset enabled)**: if the preset is disabled, or the project has no grant row for it → always rejected.
  This gate applies on **all** paths: mock calls, test runs, connectivity tests, row-count previews and create/update operations.
  In the project-grant dialog opened from "Grant" on the preset row, a status filter to the right of the search box narrows candidates to
  "All statuses / Granted / Not granted" (default "All statuses", reset whenever the dialog reopens); the list refreshes after granting or revoking.
- **Personal level (personal grant)**: constrains **create/update operations** only. Project owners and system administrators are allowed by default;
  regular members need an individual grant from an administrator, who grants them one by one in the "Grant" dialog on the preset row.
- **Calls and test runs are open to everyone**: mock calls, test runs (including draft test runs), connectivity tests
  and row-count previews **do not check personal grants**. Project members, and viewers of public projects, can run operations on these system data sources as long as the project's
  grant for the preset is valid. This is deliberate: since mock calls are open to everyone,
  adding a personal grant to calls would add no protection and would only turn system data sources into decoration nobody dares to use.
- **What is gated is "who may change configuration"**: a regular member without a personal grant **cannot** create or modify operations pointing at a system
  data source — including edits that only change the SQL and leave the datasource pointer alone. The reason: pointing an operation at a preset,
  or rewriting a system data source's SQL into a form that pulls out more data, both count as "changing this project's configuration",
  and since the call side is open to everyone, this gate is the only interception point.
- **Test before granting**: a preset can be granted to individuals only after it passes a connectivity test.
- **Connectivity tests probe by type**: the test uses the preset's hosted password by default, and can also take a temporary password for this one probe
  (never written back). MySQL / PostgreSQL / SQLite run `SELECT 1`; Redis goes through a read-only command whitelist,
  using the whitelisted `EXISTS` to probe a platform-specific key (not SQL, and it neither reads nor changes any business data).
  A failed probe counts as not tested, and the grant is refused. After changing connection parameters (host/port/database/user/type)
  or the password, the preset must be tested again; the old result no longer counts.
- **⚠ Revoking a personal grant does not cut off calls immediately**: a personal grant gates create/update operations only. Operations already configured
  **keep serving** after the personal grant is revoked (mock calls, test runs and row-count previews still work),
  because those paths no longer check personal grants. To really stop it, revoke the **project grant** or disable the preset.
  This is a trade-off in the rules, not a defect; know this when revoking a personal grant.
- **Revoking a project grant / deleting a preset removes the row (Option A)**: the system data source in the project is **deleted**,
  operations referencing it are unbound to "no datasource selected", a project default pointing at it is cleared, and personal grants are removed too.
  No snapshot keeps serving afterwards. Granting again recreates the system data source row, so operations must be rebound.
  The success toast reports the impact counts (system data sources removed, operations unbound, defaults cleared, grants removed).
- **Migration note (2026-11-16)**: on upgrade the old preset-follow rows were deleted and system data source rows were rebuilt from the current project grants.
  Administrators must add passwords to MySQL / PostgreSQL presets and pass a connectivity test, otherwise related operations are rejected with 400 at run time.
- **Write operations only on self-hosted sources**: operations with `is_write` on are always rejected for system data sources
  (the same guard applies in all four places — create/update/test run/row-count preview); write SQL allows a single INSERT / UPDATE / DELETE only.
- **Global variables and operation management require project membership**: viewers of public projects are read-only
  (create/edit/delete buttons are hidden; test runs and masked values still work); the backend write APIs answer 403 as a backstop.
- **Variable masking**: the variable list accepts `masked=true` to rewrite `value` in place as a mask (first 3 characters plus asterisks) without adding a field.

## 21. Performance tuning (environment variables) (performance-tuning)

Every switch below has a safe default — the platform runs fine without changing any of them. You only need to tune them for load tests, large templates, or admission control.

| Environment variable | Default | Effect |
|---|---|---|
| `SIMMOCK_EXPR_CACHE_SIZE` | `4096` | Number of cached compiled template expressions; `0` disables it. The cache reuses compiled output per expression text, which pays off most when templates reference the same expression repeatedly. |
| `SIMMOCK_JSON_AST_CACHE_ENTRIES` | `128` | Number of cached JSON template parse trees; `0` disables it. |
| `SIMMOCK_JSON_AST_CACHE_CHARS` | `4000000` | Total character cap for the parse-tree cache; past the cap entries are evicted LRU. |
| `SIMMOCK_JSON_AST_CACHE_MAX_ENTRY_CHARS` | `262144` | A single template larger than this many bytes is not cached as a parse tree, keeping large objects from staying resident. |
| `SIMMOCK_STATIC_RENDER_CACHE_ENTRIES` | `256` | Parent-process static render cache entry cap (content-addressed); `0` disables it. |
| `SIMMOCK_STATIC_RENDER_CACHE_BYTES` | `33554432` | Parent-process static render cache byte cap (~32MB); entries past the cap are evicted LRU. |
| `SIMMOCK_STATIC_RENDER_CACHE_MAX_ENTRY_BYTES` | `262144` | Maximum byte size for a single static rendered response to enter the parent-process cache (~256KB). |
| `SIMMOCK_RENDER_WORKERS` | `2` | Worker threads and subprocesses for the default `/mock` small-template pool (clamped to `1..16`). |
| `SIMMOCK_TOOL_RENDER_WORKERS` | `2` | Dedicated worker threads and subprocesses for editor/AI tools (`preview`/`validate`/`try`/AI `lint`, `1..16`), isolated from `/mock`. |
| `SIMMOCK_RENDER_LARGE_BYTES` | `65536` | Templates larger than this many bytes go to the isolated large-template executor and large-template subprocess pool; `0` disables size-based routing. |
| `SIMMOCK_RENDER_LARGE_WORKERS` | `1` | Worker threads and subprocesses for the large-template pool (`0..8`); `0` falls back to the default `mock` pool. |
| `SIMMOCK_RENDER_WARMUP` | `1` | Asynchronously warms the default `/mock` render subprocess pool during startup to remove first-request cold-start spikes; `0` disables it. |
| `SIMMOCK_LOG_ASYNC` | `1` | Async batching for request logs; `0` writes everything synchronously (for troubleshooting). |
| `SIMMOCK_LOG_SYNC_LOW_LOAD` | `0` | Opt-in synchronous write-through at zero concurrency; defaults to `0` (full async batching). Set to `1` for legacy immediate write-through. |
| `SIMMOCK_LOG_ASYNC_BATCH` | `100` | Maximum records persisted per batch. |
| `SIMMOCK_LOG_ASYNC_INTERVAL_MS` | `500` | Maximum background flush interval (milliseconds). |
| `SIMMOCK_LOG_ASYNC_COALESCE_MS` | `50` | Event-woken coalescing window (milliseconds, `0..5000`) to batch concurrent log writes together. |
| `SIMMOCK_LOG_QUEUE_MAX` | `1000` | In-process log queue limit; when full, records are dropped and counted, and mock responses are never blocked. |
| `SIMMOCK_UPSTREAM_SNAPSHOT_RECORD` | `1` | Enables recording `upstream_snapshots`; set to `0` to skip snapshot DB inserts and cut write amplification. |
| `SIMMOCK_MOCK_RATE_LIMIT` | `0/minute` | Optional `/mock` per-`project+IP` sliding-window limit (e.g. `600/minute`); returns HTTP `429` + `Retry-After: 1`. `0/minute` disables it. |
| `SIMMOCK_MOCK_MAX_INFLIGHT_PER_PROJECT` | `0` | Optional `/mock` per-project in-flight concurrency cap; returns HTTP `503` + `Retry-After: 1`. `0` disables it. |
| `SIMMOCK_METRICS_TOKEN` | empty | Bearer token for Prometheus `/metrics`; when empty the endpoint returns 404 (fail-closed). |
| `SIMMOCK_MOCK_CACHE_TTL_MS` | `1000` | Config-cache TTL on the mock hot path (milliseconds); `0` disables it. Caches project row/candidate APIs/response templates/bank variables; write transactions invalidate locally and short TTL covers multi-worker setups. |
| `SIMMOCK_MOCK_CACHE_ENTRIES` | `256` | Config-cache entry cap; `0` disables it. |
| `SIMMOCK_MOCK_CACHE_BYTES` | `33554432` | Config-cache byte cap (~32MB); past it entries are evicted LRU, and a single entry over the cap is not cached. |

Notes:

- **Two-tier static cache & merged IPC**: Pure static templates (no `${...}` and no `$if/$set/$raw/$switch`) are validated/rendered once in a subprocess and then cached in the **parent process** (`static_render_cache`), bypassing subprocess IPC entirely on repeat hits. Dynamic templates reuse cached parse trees/compiled expressions inside subprocesses, and requests with dynamic headers plus a dynamic body merge both into a single `mock_render` IPC call.
- **Mock config & bank variable cache**: Caches only the project row / candidate APIs / template list / bank variable snapshot, **never match outcomes or dynamic responses**. Saving projects/APIs/templates/variables or writing project vars clears the local cache immediately; multi-worker setups are at most 1 second stale.
- **Dual isolation (thread executors + subprocess pools)**: Editor/AI tools (`preview`/`validate`/`try`/`lint`) run on `tool`, large bodies run on `large`, and standard mock traffic runs on `mock`/`small`. Slow previews or large templates cannot starve `/mock` workers. Because Python rendering is GIL-bound, tune worker counts empirically against CPU cores rather than raising threads blindly.
- **Observability**: `GET /api/v1/health/ready` reports `checks.render.thread_pool`, `checks.render.process_pool` (including per-pool counts and `static_cache` hits), and `checks.log_queue`. Prometheus `/metrics` exposes per-pool queue-wait/exec sums, call outcomes, static cache gauges/counters, and mock admission rejections.
- **Full-async request logging**: By default (`SIMMOCK_LOG_SYNC_LOW_LOAD=0`), request logs enqueue without awaiting DB I/O and are coalesced into background batch commits (draining queued batches cleanly on graceful shutdown; dropping best-effort only if the queue fills). Set `SIMMOCK_LOG_SYNC_LOW_LOAD=1` or `SIMMOCK_LOG_ASYNC=0` when immediate per-request DB visibility is needed.

### Multi-replica / multi-worker architecture prerequisites (planning notes) (multi-replica-prerequisites)

In-process caches, per-process rate/inflight limiters (`SIMMOCK_MOCK_RATE_LIMIT`, `SIMMOCK_MOCK_MAX_INFLIGHT_PER_PROJECT`), and the async log queue all live inside each process. Before horizontal multi-replica scaling:
1. Move strict global rate/concurrency limits to shared external state (e.g. Redis or API gateway) so per-instance limits serve only as local backstops.
2. Tune `SIMMOCK_MOCK_CACHE_TTL_MS` (default 1000ms) for your config propagation tolerance across replicas (writes invalidate only the local instance).
3. Size MySQL `max_connections` to accommodate `replicas * workers * (pool_size + max_overflow)`.
4. Configure Prometheus to scrape `/metrics` per replica and aggregate across instances.

## 22. Command line (OpenAPI / CI) (cli-openapi)

Besides creating the initial administrator, `python -m app.cli` provides OpenAPI export, import, lint and diff,
for wiring the mock contract into CI. Commands call the platform API with a project token (create one in "Project settings → API tokens";
a read scope is enough to export and lint, import needs a write scope).

### 22.1 Export (cli-export)

```bash
export SIMMOCK_BASE_URL=http://localhost:8000
export SIMMOCK_TOKEN=<project token>
python -m app.cli openapi export --project-id 1 --output openapi.json
```

`--output -` (the default) writes to stdout; adding `?download=1` to the HTTP endpoint returns
`Content-Disposition`, so the browser downloads `{code}-openapi.json` directly.

The export is standard OpenAPI 3.1: `servers` points at `/mock/{project-code}`, each method becomes one
operation, responses are grouped by status code and Content-Type, and multiple templates use `examples`. Platform-private information
goes into `x-mock-*` extensions, so nothing is lost:

- `x-mock-api-id` / `x-mock-match-type` / `x-mock-priority` / `x-mock-variants`
- Per example: `x-mock-example-id`, `x-mock-is-default`, `x-mock-match`,
  `x-mock-delay`, `x-mock-headers`, `x-mock-response-format`; bodies that are still templates
  are additionally marked `x-mock-template: true` (`value` is the raw text, not fabricated JSON).
- When one method+path has several APIs, the highest-priority one is kept and the rest are listed in `x-mock-variants`.

### 22.2 Import (cli-import)

```bash
python -m app.cli openapi import --project-id 1 --file openapi.json --strategy rename
```

`--strategy` is `rename` (default) / `skip` / `overwrite`; equivalent to "Import OpenAPI" in the UI.

### 22.3 Lint (lint)

```bash
python -m app.cli openapi lint --file openapi.json
```

Checks: whether `openapi` is 3.x, `info.title`, non-empty `paths`, duplicate operationIds, empty
`responses`, invalid status-code keys, and whether path parameters `{id}` are declared in `parameters`.
Problems print `LINT ...` and return 1; a clean run returns 0.

### 22.4 Contract diff (CI gate) (contract-diff)

```bash
python -m app.cli openapi diff --old openapi-main.json --new openapi-pr.json
```

Output is additions, deletions and changes in JSON Pointer form (`+ /paths/~1pets`, `- ...`, `~ ...`),
ignoring `info.version` (so a release does not always report a change). Changes return 1, so it works as a CI step directly:

```yaml
- run: python -m app.cli openapi diff --old openapi-main.json --new openapi-pr.json
```

When you want "non-breaking changes only", whitelist-filter the diff result in your script (e.g. allow only `+`)
and then decide whether to let it pass.

---

## 23. AI assistant (ai-assistant)

The floating button at the bottom right opens the global AI assistant. It is available on every page after signing in (not on the sign-in page), and the conversation follows you across pages.

The button can be dragged anywhere on the page and remembers its position across reloads and page changes; it is kept inside the visible area when the window shrinks or when dragged toward an edge, and right-clicking it restores the default bottom-right position. A click still opens the assistant; only a drag moves it.

Quoted example utterances, menu paths and server-supplied group names are explanatory text; other quoted buttons, labels and notices reproduce the UI copy.

### 23.1 What it can do (ai-assistant-capability)

- **Manual Q&A**: ask something like "how do I configure pre-steps" and the answer carries manual anchors — click one to open that section.
- **Find projects / APIs**: "which projects do I have", "which APIs are in this project" — only what you are allowed to see.
- **Multi-protocol planning and preview**: AI planning and step preview cover all five protocols: HTTP, GraphQL, SSE, WebSocket and gRPC. API steps can generate `protocol` / `method` / `path` / `grpc_spec`; response-example steps can generate `sse_events` frame sequences and three-part `ws_rules`, and the approval preview shows read-only protocol summaries (SSE frame count, WS rule count, gRPC service / method and `.proto` asset) before backend pre-validation.
- **Navigation**: say "open the audit log" or "go to settings" and the assistant takes you there instead of handing you a link.
- **Call-log diagnosis**: aggregate API calls, 5xx / 4xx, unmatched requests, slow requests and recent anomalies across projects;
  the window defaults to the last 24 hours and no project or API selection is required first.
  Ask by protocol (`http` / `graphql` / `sse` / `websocket` / `grpc`) and counts, rankings and anomaly classification are filtered to that protocol first; protocol and status-code filters can be combined.
  Anomalies include 4xx / 5xx, failed render / pre-step / post-step, and unmatched requests (a successful upstream fallback does not count);
  when the result is too long, rankings and other details are trimmed first and anomaly records last.
  Before any model is configured, log questions still return a factual summary.
  Ask for "daily calls over the last 3 days" and the breakdown uses the server's UTC calendar day, covers at most
  the last 14 days, and lists the top 3 APIs and projects by calls; older days are explicitly noted as truncated.
  Ask for "success rate / error rate / average latency" and the answer gives percentages and milliseconds directly;
  the error rate is 5xx-based, and latency covers average and max. Ask for "P95 / P99 latency" and the
  percentiles are computed with the nearest-rank method together with the sample count; when the window has
  no latency samples the answer says so honestly instead of faking a percentile from the average or zero.
  Ask "which hour had the most calls" and the hourly breakdown uses UTC hours; when the window exceeds 24 hours,
  the answer says the buckets accumulate within the window rather than describing a single day.
  Ask "which IP made the most calls" and the caller ranking is scoped to projects you can see, listing at most 10 IPs
  plus the number of distinct client IPs; deduplication is capped at 1000, beyond which only a lower bound is reported.
  IPs come from the first `X-Forwarded-For` hop and can be spoofed; treat them as a troubleshooting hint, not a trusted identity.
  Ask about a status code such as "401 / 500 / 504 errors" and counts, rankings and recent anomalies are filtered to
  those codes first; whole classes ("4xx / 5xx errors") work too. How much cause detail you get depends on the log:
  platform-side rule failures (render / pre-step / post-step / unmatched / upstream fallback) name the exact failure
  point. An upstream fallback that gets no response within timeout_s is recorded as "upstream request timeout"
  (HTTP 504, header X-Mock-Fallback: timeout), classified separately from connection failures (502 / fallback
  response failed), so "upstream is slow" and "upstream unreachable" are answered apart. A 401 / 402 / 504
  configured by an API example can only be located by API, example and time — the assistant will not invent a
  business reason.
  The assistant also groups anomalies by evidence (unmatched requests, execution failures,
  upstream request timeouts, upstream connection failures, statuses configured by an example,
  statuses without a recorded failure rule, slow requests): each kind lists its count, share,
  status codes, rules, and first/last occurrence; when a list is trimmed, the answer says only
  the first few are shown. Every kind except unmatched requests also lists the top 3 APIs of
  that kind by count, answering which API concentrates the failures; a trimmed API list says
  only the first few are shown.
  "Status configured by an example" requires example evidence in the log, may be intentional, and is
  never reported as a platform failure. A status with no failure rule and no example evidence is
  reported as "status without a failure rule" and left for investigation — the assistant will not
  assert whether it was intentional or a platform failure.
  The assistant also compares this window with the adjacent equal-length previous window: it reports
  the call-volume change and ratio (when the previous window had no calls, it says there is no
  baseline instead of computing a ratio), plus status codes, failure rules and anomaly kinds seen
  for the first time. Trimmed lists say only the first few are shown, and a 0-vs-0 comparison is
  omitted when neither window has calls.
- **Page context (optional)**: the current page is background, not a prerequisite. Questions about "all projects" or
  "which project" are not narrowed by the current project / API; that context is used only when you say "this project" or "this API".

### 23.2 Authorization boundary (ai-assistant-scope)

The assistant can carry out writes: create, update or delete projects, APIs, variables and assets, and generate response templates, pre-steps and Data Bank operations. Queries still return only what you are allowed to see.

Nothing is written until you approve it. Every send goes through the multi-stage V2 orchestrator (read-only discovery, outline confirmation when needed, deterministic template/SQL verification, and AI semantic review), and the task card executes steps one by one:

- **Live planning progress**: while planning runs, the assistant bubble streams stage updates (inspecting projects and data sources, drafting the outline, verifying mock template syntax, and checking requirement coverage) instead of showing a static spinner.
- **Two-stage outline confirmation**: complex, cross-domain, batch, or manual-handoff requests first present a "Confirm execution outline" card showing what AI will run automatically, what manual action is needed, and default assumptions. You can add notes and click "Revise outline", or click "Confirm & compile steps" to generate detailed executable steps. While confirming or revising, the card switches to the same blue live-progress pill used when sending a new message (with SSE stage updates and keepalive protection for complex tasks). Simple single-domain requests bypass this card and go straight to step approval.
- **Manual handoff checkpoints**: when a multi-step request includes an action without an AI write tool (such as configuring a database data source or uploading a `.proto` contract for a gRPC API), AI runs the preceding executable steps first and pauses at a manual checkpoint with a direct button to "Project settings → Data Sources" or Asset Library. After uploading the `.proto` in the Asset Library, click "Done, continue" so AI re-probes the library, binds the new `.proto` asset to `grpc_spec.proto_asset_key` and compiles the remaining steps automatically, or click "Skip & continue" to proceed with non-dependent steps.

- **One focus at a time**: the task card highlights exactly one current focus step; other steps collapse into a read-only summary, so only one step expands its write actions at a time.
- **Plan first, then approve**: the task card lists the steps, their status and the impact scope. A step in "Awaiting approval" runs only after you press "Approve step";
  while its dependencies are unfinished the button is disabled and the card says "This step can be approved only after its dependencies complete."
  When a task has more than one step, both "Approve step" and "Report a problem" include a dropdown caret to switch between single-step mode (default) and batch mode: "Approve all" sequentially approves and runs non-delete steps and automatically pauses at any irreversible delete step for individual impact review; "Reject all" cancels the entire task card. Single-step tasks do not show the caret.
- **Try It execution and AI attribution**: the assistant can send in-process "Try It" mock requests (`api.try_send`) after task-card approval across all five protocols: HTTP and GraphQL run real matching, pre/post steps and template rendering; SSE collects event frames in a bounded window (at most 50 frames or 10 seconds); WebSocket performs the handshake and collects `on_connect` / `on_message` frames from `ws_rules` (at most 5 seconds or 20 frames); gRPC validates the `.proto` and `grpc_spec` contract and returns a copyable standard `grpcurl -plaintext` command (the browser does not send HTTP/2 binary frames). The resulting call log carries an "AI" badge and the triggering username (also shown under Source in the log detail drawer). Write operations executed by the AI assistant also display an "AI" badge next to the actor in Audit Logs.
- **Approval carries the grant**: approving automatically registers the step's authorization, except for `per_action` steps (deletions, for example), which must be approved individually every time.
- **View or edit before approving**: "View or edit" (read-only steps show "View details") opens a read-only list of the fields this step will write, laid out as field sub-headings with indented body text, and multi-line descriptions render as markdown; press "Edit" inside the panel to change them. On a step awaiting approval, edits are submitted together with "Approve step"; blocked / failed steps use "Save changes" first. Changed fields are marked "AI original description, edited".
- **Follow up on an API you just created**: in the same conversation and project, ask the assistant to update that API or add a response example. If no API is selected from the page or context tray, the assistant uses a completed creation task only when it identifies exactly one API you can still edit. Otherwise, attach the target API to the context tray and send the request again. The step still requires approval.
- **Report a problem and re-plan**: "Report a problem" with a note makes the assistant assess the impact and propose a new plan;
  the panel states that this is a re-plan request and does not delete the step. The proposal marks steps "New / Changed / Kept", and you choose "Confirm replan" or "Keep the original plan".
- **Clarifications**: a task waiting for input shows "Information needed"; in the clarification area, fill in the answers and press "Submit answers", then review and approve the steps. If the plan itself is wrong, expand "Plan is wrong - report a problem and re-plan" in the same area, choose the target step, add a note, and submit it separately. These are two separate APIs with different feedback.
- **Paged plan card**: a step status bar sits above the plan (green completed, yellow skipped, red blocked, blue running); click a segment to jump to that step; the current page is marked with a dot above its segment. The plan card shows one step per page - use Previous / Next to move between them (the arrow that would do nothing is hidden on the first/last page) - and write actions expand only on the current focus page. The card header keeps a single status icon (hover or screen readers give the status text) instead of repeating text labels such as "Blocked"; the summary is split under the Plan / What I will do / Note sub-headings. The step body renders as a "What I will do" document block (paragraphs, lists and sub-headings supported), "Key values" are grouped separately and show the exact stored values from the backend form (such as name and status code), and the approval gate sits next to the action row in its own color. A "Targets" section names the API / response template / bank operation / project this step acts on; when a name cannot be resolved it shows "Deleted or unavailable" instead of an internal id.
- **Task summary**: when one conversation has several tasks, use the task summary bar to locate the current task; the bar hides automatically when there is only one task and no error.
- **Local files**: upload local binary files to the asset library first; the assistant does not upload them for you and does not register chat images as asset-library material. An http(s) URL only registers the address; the platform does not fetch it. After uploading, return to the composer and send the original request again - the platform does not continue automatically.
- **Live page sync and draft protection**: after the assistant creates, updates, or deletes projects, directories, APIs, response examples, pre/post steps, Data Bank operations, variables, or assets—or runs Try It—open views and drawers refresh automatically (workbench tree, API detail, example editor, Data Bank, project variables, asset library, project list, project settings, call logs, and log stats) without a manual reload. When you have unsaved edits on the same item, the page keeps your local draft and shows a warning instead of overwriting it; when the assistant deletes the API or project you are currently viewing, the page bypasses the unsaved-changes leave prompt and navigates back to the parent list.
- **Task-level actions**: while a task is running several approved steps you can "Pause task" and resume later; while it waits for your approval there is nothing to pause, so the button is hidden. "Continue" and "Cancel task" are also available; a failed step offers "Retry step".
- **Every action goes through the API with an audit trail.** Confirmation cards created by the older version ("Confirm", "Delete confirmation") still render as-is in history,
  but every new send uses the task card; legacy V1 write endpoints are permanently closed with no runtime fallback switch in System Settings (AI settings live under the AI Config, Outbound Security, and Storage tabs of System Settings).

Two boundaries still hold:

- A zero-step, plain-answer turn does not guess a target. Editing an API requires that API to come from context or an explicit target.
- A plan that references an API or example outside the current context is blocked. Exception: the page you are on (the API and response template it edits, plus the upstream APIs/examples directly referenced by that API's templates or pre/post steps) counts as context automatically and does not need to be attached first. Otherwise use a step-output reference, or attach that API to the context first.

### 23.3 Personal AI configuration (ai-assistant-config)

- **Entry**: avatar at the bottom left → "Personal center" → "AI settings" tab. The "Open settings" action shown when nothing is configured takes you to the same page (the assistant panel stays open).
- **Yours alone**: create, edit, delete, test and choose-default affect only your account; even a system administrator cannot see your config or key.
- **Default rule**: if you have no usable default yet (a personal config or a granted system config), the first enabled config
  becomes your personal default automatically; later additions must be switched manually.
  Deleting a config that a conversation references marks that conversation as invalid so you can pick another.
- **Granted system configurations**: system configurations granted to you are merged into the same list as your personal
configs and carry a “System” tag. You can view them, enable or disable them for yourself, and set one as default, but cannot
edit or delete them. Disabling affects only you: your default is cleared if it pointed there, and the picker and resolution
no longer select it; enabling it again restores it. A system config without a key is marked “Unavailable: no key configured”
and cannot be set as default.
- **Address limits**: a non-administrator may use public addresses only and **cannot set a personal outbound proxy** — leave it empty
  to use the global proxy. Intranet / loopback addresses are rejected.
- **Resolution and grants**: see §20.2. Project-level AI configs have been removed, so project actions no longer have a "project config first" rule.

### 23.4 FAQ (ai-assistant-faq)

- **"Not configured"**: the panel says "No AI configuration is available yet — add or enable one under Personal center → AI settings". Open "Personal center → AI settings" and check that a configuration is selectable, or ask your administrator to open a system config under "System settings → AI config".
- **History**: the "History" entry is the clock icon in the panel header; "New chat" starts another conversation, created by its first question.
- **Stop**: pressing "Stop" only stops the current display; the full answer the backend already computed is still recorded in history.
- **While analyzing**: planning and the first streamed packet show a blue loading pill with a spinner. When planning finishes, the view stays at the question you asked instead of jumping to the bottom; it scrolls to your latest input only when you send a new question.
- **Manual citations**: the "Manual" chips under an answer are manual sections. "Open manual" opens the manual on the right and scrolls to the section.

### 23.5 Context (ai-assistant-context)

The "Context" area at the top of the tray lists everything this turn will send. "Add context" attaches the current page or API, and "Remove this context" drops a single item. With nothing attached it reads "No page context attached".

The current page also counts as context: while you are on a response-template editor, the API and template it edits, plus the upstream APIs/examples they directly reference, can be used by the plan without attaching them first. Tray items are additional explicit material that can persist across pages.

Items are grouped under "Current API", "Page" and "Dialog". You can keep several at once: open API A, then API B, and both stay in the tray so the assistant can use them together. Switching projects clears the tray and shows "Project switched — context items cleared (add again if needed)".

Badges on the assistant message say how each item was used: "Target: {name}" is what this turn changes, "Ref: {name}" is material used for comparison, and "Unused: {name}" is an item this turn did not use. When a key item is missing, the panel adds a notice: "Missing from context: {names}. The answer may be incomplete — attach the related API or page and try again for better accuracy." Attach that API or page and ask again.

### 23.6 Selection and outside changes (ai-assistant-selection)

Select part of a response template in the template editor and ask a question; the selection travels with the current page state (`page_state.selection`). Every send reads the selection at that moment, so it is not consumed once.

- **The selection is a hint, not a hard constraint**: the backend appends the selected text to the instruction with a note to change only that area where possible,
  but it does not replace text server-side. The result may still change content outside the selection.
- **The V2 task flow has no "outside changes" confirmation card**: the task card shows the full change and impact per step; review the step form and diff before approving.
- **Page-bound result cards still let you review before writing**: "Apply and test run" and "Apply and save" show a side-by-side diff of the current and generated result, and only overwrite after confirmation.
- The selection only applies to editors that register a page bridge; when the page is closed or navigated away, `page_state` is empty and no selection is sent.

### 23.7 Images and vision models (ai-assistant-images)

There are three ways to attach an image: paste into the composer, drag it onto the composer, or use "Add image" to pick a file. "Remove image" drops a pending attachment, and "Uploading images…" appears while an upload is in progress.

The browser compresses the file first: the long edge is scaled to 2048, WebP at quality 0.82 is preferred, and JPEG is the fallback. The server decodes and validates it again, accepting only static PNG, JPEG and WebP images up to 40 megapixels and 10MB per file. An oversized file produces "Image {name} exceeds 10MB and was skipped"; an unsupported type produces "Only PNG / JPEG / WebP images are supported"; a failed upload produces "Image upload failed".

One message can carry up to 6 images, controlled by `ai_image_per_message_max`. One model request can carry up to 8, controlled by `ai_image_per_request_max`; that budget includes the current message plus images backfilled from history, and the current message wins when the budget runs out.

Under the pending images you will see "Images will be sent to the current model service and kept for {days} days before automatic cleanup", with the day count set by your administrator. After expiry the message shows "Image expired"; while loading it says "Loading image", "View full image" opens an in-app preview; if the original fails to load, the thumbnail stays visible.

Navigation commands do not accept images: "Navigation commands do not support images; attached images were cleared". If the current message has images but the model does not have "Vision input" enabled, the request is rejected with "The current model does not support image input; switch to a vision-capable model or remove the images". Enable "Vision input" for a vision-capable model in "System Settings → AI Config" or "Personal AI settings", or remove the images and send again.

Administrators tune image policy in the "Storage" tab of "System Settings": `ai_image_enabled` is the master switch and the first row of the AI images block; when off, the rest of the block's image settings are hidden (rows with unsaved edits stay visible so they can be saved or reset), the chat composer hides image entry points and the backend rejects uploads, while existing images stay readable — turning it back on restores the settings. Saving applies immediately: if the assistant panel is already open, the image button and any attached pending images are hidden or cleared at once, and come back as soon as the switch is saved on again — there is no need to reopen the assistant. A change made by another administrator elsewhere takes effect the next time the assistant is opened. `ai_image_storage_backend` selects where AI images are stored (`local` server disk, `db` database, `s3` S3-compatible object storage; switching affects new images only). `ai_image_retention_days` sets retention (1–365, default 7); `ai_image_cleanup_interval_h` the cleanup interval (default 24 hours); `ai_image_cleanup_batch` the rows per cleanup pass (default 200); `ai_image_per_message_max` images per message (default 6); `ai_image_per_request_max` images per model request (default 8); `ai_image_session_quota_mb` the per-conversation quota (default 100MB); and `ai_image_user_quota_mb` the per-user quota (default 500MB). The per-user quota is checked at upload time and the per-conversation quota when images are bound to a message; clean up old images when either is exceeded.

Quoted strings in this section are the UI copy; backticked keys and numbers are explanatory text.

### 23.8 Storage backends (ai-assistant-storage)

A shared storage layer holds the bytes for avatars, asset-library files and AI images. The backend dropdowns for avatars, the asset library and AI images all live in the "Storage" tab of "System Settings" (AI images are inside the AI images block). Each has three options:

- "Database (db)"
- "Server local disk (local)"
- "S3-compatible object storage (s3, OSS/MinIO)"

The four S3 fields appear only when an s3 backend is selected: `storage_s3_endpoint`, `storage_s3_bucket`, `storage_s3_region` and `storage_s3_path_prefix`. Credentials live under "S3 credentials"; "Access Key" and "Secret Key" must be filled or cleared together, otherwise you get "Access Key and Secret Key must be filled or cleared together". Saved secrets are never displayed again.

Switching backends affects new uploads only: existing assets and images keep reading from their own source. The defaults are `db` for avatars and the asset library, and `local` for AI images; the deployment guide covers the operational requirements and backup differences of all three.

The storage layer enforces a `(source, sha256)` unique constraint to deduplicate identical bytes (with content-addressed keys on `local` and `s3` so concurrent identical uploads never leave duplicate copies). Once an asset is deleted or converted to a link, a project is deleted, an avatar is replaced, or AI/comment images are purged, any storage object no longer referenced by assets, AI images, comment images, or user avatars is automatically reclaimed across `db`, `local`, and `s3` by the scheduled cleanup task after a 24-hour grace period. Quoted strings in this section are the UI copy; backticked keys are explanatory text. "Storage" is the settings group tab supplied by the server.

### 23.9 Unified entry and page context (ai-assistant-entry)

- **There is only one entry**: the floating button at the bottom right opens the same assistant on the workbench, API detail, data bank and settings pages; it is hidden on the sign-in page. The conversation follows you across pages and is only broken by "New chat". You can drag the button and its position is remembered; right-click it to restore the default position.
- **The page chip is read-only**: when an editor or the data-bank operation dialog is open, the assistant shows a read-only label for the current page (`page_state`); clicking it does nothing. Navigating away or closing the dialog hides the chip, and the next send carries no stale page state.
- **Every send reads the current state**: `page_state` travels with the request only; it is not written into conversation history or logs. The current template, selection and sample values are read at send time.
- **Sample hint dialog**: it appears only when this round is classified as "generate template" or "generate SQL". For templates you can switch between "sample request / expected sample"; SQL has a single note box.
  "Generate directly" is the primary button (focused on open, Enter triggers it), while "Generate with sample" is disabled when the text is empty; closing / ESC / clicking the mask all mean generate directly and do not block the round.
- **Closing the overlay is not cancelling**: generation continues and the result still enters conversation history; reopen the assistant to see it.

### 23.10 Generated action cards and variable recommendations (ai-assistant-actions)

- **Three ways to land a template result** (shown only when the response-template editor's page bridge is available):
  `Apply to editor` fills the editor draft without saving; `Apply and test run` first shows a side-by-side diff for confirmation, saves, then opens Try It; `Apply and save` confirms, saves and stays in the editor.
  Read-only members can only use "Apply to editor"; test run and save are rejected with the reason.
- **Two ways to land a SQL result** (shown only when the data-bank operation dialog's page bridge is available):
  `Fill form` writes the generated SQL into the current operation form; `Fill form and test run` fills it and immediately runs a test run. Both change only the draft; you still must click save in the operation dialog to persist it.
- **Variable recommendations**: the SQL result card lists variable names and value paths below. Select rows and click "Add selected variables", or use "Select all" / "Ignore";
  rows with an existing name or an invalid name are marked and cannot be selected. Adding writes only the form draft and shows "Selected variables added as draft" (partial success names the skipped rows);
  it never saves automatically. When no matching operation is open, the button becomes "Open matching operation".
- **Degradation after the target page closes**: the result card stays in the conversation, but write-back buttons are disabled with a reason — the response template shows "This result came from another editor page; please regenerate",
  and the data bank shows "The data bank operation dialog is not ready; open the matching operation before filling variables". When there is no page bridge but the server can confirm an action, it falls back to the classic "Confirm".
- **Historical action cards are not restored**: conversation history restores message text, citations and task cards only; action cards (with their apply buttons and variable recommendations) are not restored.
  Generate another round on the relevant page when you need to apply again.

### 23.11 Operation permissions (ai-assistant-permissions)

AI write operations are authorized per account. Open "Operation permissions" from the assistant panel. The four switches are "Create data", "Update data", "Delete data" and "Data source query"; **all are off by default**.

- **A second confirmation is still required**: a switch only lets the assistant propose that action. The existing "plan first, then approve" grant and confirmation flow is unchanged, and deletions still need a separate approval every time.
- **Q&A still works when off**: with any switch off, the assistant can still answer questions, look up projects and APIs, and give manual steps; it just cannot perform write operations for you.
- **Administrators are not exempt**: a platform administrator must enable the switches on their own account; the administrator role does not bypass them.
- **Project permissions still apply**: the switches never replace project membership and role checks. A non-member or a user without write permission still cannot write through the assistant.
- **Datasource queries still need project grants**: after "Data source query" is on, generated SQL can read only datasources already authorized for that project; unsupported types such as Redis are still rejected.
- **Undo is not restricted**: undoing an applied action (`undo`) does not go through these switches; turning any switch off does not stop you from reverting your own change.
- **Denial notice**: when a switch is off the assistant first gives manual steps for that operation, then explains "I can't create/update/delete/query it for you directly" and shows "Operation permission required" with an "Enable" action; both the text and the notice are restored from history after a refresh or when you reopen that conversation.
- **Personal AI settings no longer show price fields**: the fields are name, API address, key, model, protocol, probe mode, vision support, timeout, token budget, notes and proxy (administrators only). Stored prices remain on the backend for cost reporting.

### 23.12 Data bank writes and page echo (ai-assistant-write-echo)

When the assistant generates or updates a data bank operation, the result is echoed directly onto the page you are looking at. There are two paths, depending on whether the operation dialog is open:

- **Key fields are visible on the approval card**: the data bank operation approval card does not depend on the edit form being expanded — it always shows the key information: operation name, a data source dropdown (the AI suggests one first; you can change it), the SQL read-only block (always present for new operations; may be empty for updates where the AI did not change the SQL), plus fields such as timeout and row limit. Long SQL is collapsed; click "Expand" to see the full text, and "Copy SQL" always copies the full text. The data source shows its name, never a bare id.
- **Approval is blocked without a data source**: when the project has no data source yet, the card shows "This project has no data source. Add one in project settings first." and the step cannot be approved; add a data source in project settings first, then come back.
- **With the dialog open it is a prefill, not a save**: when the data bank operation dialog is open, approving fills the open form only; the receipt says "Filled the open form; not saved yet" — you still need to click save yourself to persist it. If the dialog is unavailable (for example it was closed), the card shows "Not applied: target form unavailable" with an "Open and fill" button; cancelling the overwrite confirmation shows no red failure and the form keeps its original values.
- **With no dialog open, the write lands and the list echoes it**: when no dialog is open, approving creates or updates the operation in the background; the data bank list of the same project refreshes automatically and switches to the "Operations" tab; a record hit on the current page is highlighted for about 3 seconds.
- **A blocked single create opens directly**: when a single new record is hidden behind pagination or filters (not on the current page), and the drawer is visible, the project is writable and there is no unsaved form, the record's edit dialog opens directly for you to confirm.
- **Boundaries of batches and updates**: batch create/update only refreshes the list and highlights records hit on the current page; it never opens dialogs one by one. An update likewise only refreshes and highlights; nothing opens automatically when the project is read-only or an unsaved form exists; events from other projects never refresh the current project's list.
- **Task copy is split under sub-headings**: the task summary and step notes are split into blocks under sub-headings, and multi-step numbered lists are rendered as separate paragraphs; single line breaks are shown as line breaks, so long SQL and notes do not squash into one lump.

---

## 24. Multi-protocol support (multi-protocol)

Besides HTTP, the workbench also supports GraphQL, SSE, WebSocket and gRPC APIs. APIs, response templates and call logs are still organized per project; this chapter explains the configuration and differences of each protocol.

### 24.1 Protocol types and creation (protocol-types)

An API supports 5 protocols:

| Protocol | Badge | Default method | Allowed methods | Path placeholder |
|---|---|---|---|---|
| HTTP | Method name (e.g. `GET`) | `GET` | GET / POST / PUT / DELETE / PATCH / HEAD / OPTIONS | `/api/path` |
| GraphQL | `GQL` | `POST` | POST / GET | `/graphql` |
| SSE | `SSE` | `GET` | GET / POST | `/events/stream` |
| WebSocket | `WS` | `GET` | GET only (locked) | `/ws/chat` |
| gRPC | `gRPC` | `POST` | POST only (locked) | `pkg.Service/Method` |

- Click new API on the directory tree toolbar and choose the protocol, name and path in the dialog; the protocol dropdown also sits at the top of "API details", and switching prompts for confirmation (it resets the request method and keeps the existing response content).
- The request method of WebSocket and gRPC is fixed by the protocol; the dropdown shows "The request method is fixed for this protocol".
- Directory tree search supports `protocol:` filters: `protocol:graphql`, `protocol:sse`, `protocol:ws`, `protocol:grpc` (also `protocol:websocket`, `protocol:gql`, `protocol:http`); they can be combined with `method:` and plain keywords.
- The call log list adds a protocol filter in the expanded filter area, and the method column uses the unified protocol badge so protocols such as `GQL`, `WS` and `gRPC` show their short names. The request line in the log detail drawer also shows the protocol badge; hover to see "protocol · method path".

### 24.2 GraphQL matching and responses (graphql-mock)

A GraphQL API is handled as an HTTP request, defaults to the path `/graphql`, and supports `POST` (JSON body with `query`, `operationName` and `variables`) and `GET` (the same `query`, `operationName` and `variables` query parameters, with `variables` as a JSON string).

Match conditions can use:

- `operationName`: fill in "operationName" in the match helper, or use `operationName` / `operation_name` / `$.operationName` / `jsonpath:$.operationName` directly as the condition key; besides equality it supports `exists` / `absent` operators.
- `variables`: add a variable in the match helper to generate a `jsonpath:$.variables.<name>` condition (the `$.variables.<name>` and `variables.<name>` forms are also accepted); values support equality, contains, regex and other operators.
- Example GraphQL request body:

```json
{
  "query": "query GetUser($id: ID!) { user(id: $id) { id name } }",
  "operationName": "GetUser",
  "variables": { "id": "u-1" }
}
```

- The default blank structure of a response template is `{"data":{},"errors":[]}`; GraphQL business errors still return HTTP 200 and are described in the response body's `errors` array, while HTTP status codes describe transport-level errors.
- The response template format is fixed to JSON: the editor shows a read-only `JSON` format badge and does not offer XML / HTML / Text / asset format switching.
- The "Try It" drawer provides a GraphQL request builder: enter Query, Variables (must be a valid JSON object) and Operation name separately; `POST` sends an `application/json` body, while `GET` writes Query, Operation name and variables into URL query parameters.

### 24.3 SSE event streams (sse-mock)

An SSE API uses `text/event-stream` and can configure a list of event frames (`sse_events`) in the response template:

| Field | Description |
|---|---|
| `event` | Event name; defaults to `message` when empty |
| `id` | Optional event ID |
| `delay_ms` | Delay in milliseconds before sending the frame, range `0 ~ 30000 ms` |
| `data` | Frame payload; template variables are supported, and multi-line text is split into multiple `data:` lines |

- A frame's wire format looks like:

```text
id: 1
event: message
data: hello

event: done
data: [DONE]
```

- The editor provides "Add frame", "Add blank frame" and "Add done frame", and previews the wire format live below the response body; a `delay_ms` above `30000 ms` shows "Delay exceeds 30000 ms and may trigger a server timeout".
- The SSE mode of the "Try It" drawer reads event frames incrementally with `Accept: text/event-stream` and displays them one by one; you can stop at any time. At most the latest 500 frames are kept, with a truncation notice beyond that.

### 24.4 WebSocket bidirectional rules (websocket-mock)

A WebSocket API always uses `GET` and handshakes with 101. The response template describes on-connect pushes, message replies and interval pushes through `ws_rules`:

```json
{
  "on_connect": [{ "frame_type": "text", "payload": "welcome" }],
  "on_message": [
    {
      "match_operator": "equalTo",
      "match_value": "ping",
      "reply_delay_ms": 0,
      "replies": [{ "frame_type": "text", "payload": "pong" }]
    }
  ],
  "interval_push": { "enabled": false, "interval_ms": 1000, "frame_type": "text", "payload": "tick" }
}
```

- Handshake subprotocol: set `Sec-WebSocket-Protocol` in match conditions or handshake response headers (match condition keys are case-insensitive); when it matches, the server writes the selected subprotocol back in the handshake response.
- The handshake status is fixed to `101 Switching Protocols`: the editor locks the status input to `101`, and template-level delay does not apply to the WebSocket handshake; frame-level delays are controlled only by `reply_delay_ms` and `interval_ms` inside the rules.
- `on_connect`: frames pushed immediately after connecting; `on_message`: matches inbound messages by match operator and value and replies after `reply_delay_ms` (`0 ~ 30000 ms`); multiple rules and multiple reply frames are supported, and the move up / move down buttons in the rule card header reorder rule matching.
- `interval_push`: once enabled, pushes periodically at `interval_ms` (`10 ~ 30000 ms`), supporting both text and `base64:` binary frames.
- Frame types are text and binary; a binary frame's `payload` is validated live in the editor for the `base64:` prefix and valid Base64 content, and invalid content shows an error below the frame.
- The "Try It" drawer can connect to `ws://` / `wss://` URLs, send text or `base64:` binary frames and show the send/receive log; because native browser WebSocket cannot set custom handshake headers, only the subprotocol input can set `Sec-WebSocket-Protocol`, and the UI shows a notice about this limit.

### 24.5 gRPC configuration and command export (grpc-mock)

- In "API details → gRPC configuration", choose a `.proto` asset of the project (upload the `.proto` file in the asset library first), fill in `service` (e.g. `chat.ChatService`), `method_name` (e.g. `StreamChat`) and `call_type` (`unary` / `server_streaming` / `client_streaming` / `bidi_streaming`). "Allow server reflection" currently only persists interface configuration; the gateway does not serve live gRPC Server Reflection yet, so pass a local `.proto` file with `-proto` when debugging. Clicking "Sync path" sets the API path to `service/method`.
- Response templates control gRPC status through response headers: `grpc-status` (`0` means success) and `grpc-message`; the editor provides a "Quick add gRPC response headers" button.
- The response template format is fixed to ProtoJSON (shown as a read-only `ProtoJSON` badge): the response body is encoded via the Proto3 JSON mapping into native Protobuf binary frames; use Base64 strings for `.proto` `bytes` fields, and JSON arrays for Server / Bidi streaming to send frame by frame.
- Browsers cannot send native HTTP/2 gRPC frames directly; the "Try It" drawer shows a configuration summary and a copyable `grpcurl` command:

```bash
grpcurl -plaintext -H 'x-simmock-project: demo' -d '{}' 'localhost:8000' 'chat.ChatService/StreamChat'
```

- "Copy grpcurl command" generates the command from the current `service` / `method_name` and API address, automatically adding the project routing header `-H 'x-simmock-project: <code>'` and `-d '{}'`; when no host can be parsed from the address it falls back to `127.0.0.1:8000`, and when no configuration is filled it falls back to `pkg.Service/Method`. The command routes through `x-simmock-project` only; live reflection is not enabled by the gateway yet, so specify a local `.proto` file with `-proto <file.proto>`.
