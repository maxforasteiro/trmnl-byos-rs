# Web admin UI & authentication spec (terminus-ruby → Rust)

Source of truth: `/Users/maximilianforasteiro/code/terminus-ruby` (Hanami 3.0.3, hanami-view, Rodauth 2.52 via Roda, htmx 4 (gem `htmx` 4.2.0, npm `htmx.org ^4.0.0`), Alpine 3.15, CodeMirror 6, Postgres). Scope: everything that is not `/api/*` (API is specced elsewhere). The Rust port copies `app/assets/css/**`, icons, logos, fonts verbatim (see §12).

Conventions: "ERB: path" = file under `app/templates/` (Ruby repo). Static prose (popover help text, problem-details page) lives in those templates and is to be **copied verbatim** from the named ERB; only structure/ids/titles are listed here. Ruby DB is Postgres (citext, jsonb, ILIKE); the port uses SQLite → `ILIKE '%q%'` becomes `LIKE '%q%' COLLATE NOCASE` (escape `%`/`_` is NOT done in Ruby; keep simple).

---------------------------------------------------------------------
## 1. Request pipeline, sessions, CSRF, security

### 1.1 Middleware order (config/routes.rb)
1. `Rack::Attack` (§1.5) 2. `Aspects::Designs::Middleware` pattern `/preview/(?<id>.+)` (design live preview; see Designs spec) 3. `Rack::Static` root `public`, urls: `/.well-known/security.txt`, `/fonts`, `/robots.txt`, `/uploads` 4. `Rack::Deflater` (gzip) 5. Authentication slice middleware (Roda/Rodauth) mounted at `/` (see §2) — it handles `/login /logout /register /me/* /api/jwt` and exposes `env["rodauth"]`; also mounts Sidekiq Web at `/sidekiq` behind `SidekiqAuth` (requires logged-in account via `rodauth.require_account`; port may drop Sidekiq Web). 6. Hanami router.

Static route precedence: Hanami router matches static segments before `:id` (so `/devices/new` beats `/devices/:id`, `/extensions/gallery` beats `/extensions/:id/...`). In axum register literal routes; `matchit` already does this.

### 1.2 Cookie session
`config.actions.sessions = :cookie, {key: "terminus.session", secret: settings.app_secret, expire_after: 3600}` (Rack::Session::Cookie, signed+encrypted by Rack with `APP_SECRET`, ≥64 chars; default random `SecureRandom.hex(40)` if unset → sessions die on restart). Holds: Rodauth session keys (`account_id` = user id, session id for active_sessions, expiration timestamps), Hanami flash (`_flash`), CSRF token (`_csrf_token`). Port: signed cookie (e.g. tower-sessions/axum-extra signed cookie jar), `HttpOnly`, `SameSite=Lax`, name `terminus.session`, 1 h `expire_after` (cookie max-age/refresh is Rack's: expires 1 h from last write). Real session expiry is Rodauth's (§2.4).

### 1.3 Flash
Hanami flash: set with `response.flash[:notice|:alert] = text` (shows on the NEXT request, then cleared) or `flash.now[:alert]` (same request). Rendered in app layout (§3) as
```html
<div class="site-alert"><p>TEXT</p></div>   <!-- if alert -->
<div class="site-notice"><p>TEXT</p></div>  <!-- if notice -->
```
inside `<main class="site-body">` before page content (alert first). Rodauth flash is copied into the Hanami flash (see §2.5). Keys are only `alert` and `notice`.

### 1.4 CSRF
Hanami actions with sessions enabled enable CSRF protection: all non-GET/HEAD/OPTIONS/TRACE requests to Hanami (admin) actions must carry the session token as form param `_csrf_token` or header `X-CSRF-Token`; otherwise 403 (Hanami `InvalidCSRFTokenError`, handled → HTTP 403). Hanami `form_for` auto-emits `<input type="hidden" name="_csrf_token" value="…">` and for PUT/PATCH/DELETE also `<input type="hidden" name="_method" value="put">` (form method is POST; Rack::MethodOverride). htmx-driven forms (`hx-put`, `hx-delete`, `hx-post` on the same form) submit the form fields incl. hidden `_csrf_token`, so no separate header is configured (no JS hook for CSRF exists in app.js). Rodauth forms use Rodauth's own `rodauth.csrf_tag` (Roda route_csrf, field `_csrf`) — separate token.
**Port:** one token per session; hidden `_csrf_token` in every form (incl. delete forms), accept `X-CSRF-Token` header too; 403 on mismatch. `_method` override for browser (non-htmx) form fallbacks: support `_method` = put/delete on POST. API routes (`/api/*`) are not CSRF protected (they use API key / JWT).

### 1.5 Rack::Attack (rate limiting; backed by Redis, `KEYVALUE_URL`)
* Safelist (never throttled/blocked): client IP in `10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 127.0.0.1, ::1` + `RACK_ATTACK_ALLOWED_SUBNETS` (comma+space-separated CIDRs).
* Blocklist: blank `User-Agent`.
* Throttle `ip`: 300 req / 300 s per IP. Throttle `login`: 5 POST `/login` / 60 s keyed by lowercased whitespace-stripped `login` param. Throttle `api_setup`: 10 / 180 s per IP on path `/api/setup`.
* Throttled response: `503`, body `Server Error`, no headers. Port: tower-governor or in-memory equivalents (Redis not required); keep numbers.

### 1.6 CSP (`Content-Security-Policy`)
Hanami default CSP with `manifest-src 'self'`, `script-src` += `'unsafe-eval' 'unsafe-inline'`, then for keys child/connect/font/frame/img/media/script/style-src append ` https://trmnl.com` + each URI in `ALLOWED_URIS` (comma-separated, https only). Hanami default policy (for reference, pre-append): `base-uri 'self'; child-src 'self'; connect-src 'self'; default-src 'none'; font-src 'self'; form-action 'self'; frame-ancestors 'self'; frame-src 'self'; img-src 'self' https: data:; media-src 'self'; object-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline' https:`. Resulting needs: layout loads trmnl.com CSS/JS only for extension preview layout (§ extension layout), so keep `https://trmnl.com` allowed. Port may emit a similar policy; must allow inline scripts/styles and `unsafe-eval` (Alpine standard build uses `new Function`).
Other headers Hanami sets by default: `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `X-XSS-Protection: 1; mode=block`.

### 1.7 Error semantics
* Invalid path params (`:id` not integer) or record missing in many actions → `halt :unprocessable_content` → **422** with Hanami default body (`Unprocessable Content`). Missing record on show/edit: the Ruby actually calls `repository.find` returning nil and the view crashes → 500 (`public/500.html`) for some pages. The port should return 404 for unknown ids (documented improvement) and 422 for non-integer ids.
* Unknown route → 404 `public/404.html`; unhandled error → 500 `public/500.html` (both static HTML copied verbatim, 57 lines each).
* DB errors are caught in the base `Action` and re-render the *form* with `flash.now[:alert]` (status 200 — Hanami default `response.render`; no 4xx set): 
  * unique violation → `"<Key capitalized> must be unique. Please use a value other than \"<value>\"."` (key/value from PG detail `Key (name)=(value)`; e.g. `Name must be unique. Please use a value other than "demo".`)
  * enum/type error (Dry::Types::SchemaError) → `Invalid value for <key>: "<value>". Use: a, b, or c.`
  * FK violation → ``Invalid `<key>` value: <value>. Does not exist.``
  * numeric out of range → `<Detail capitalized>. Use a smaller value.`
  Port: map SQLite UNIQUE/FK/CHECK errors to these same sentences with the column name and value.

### 1.8 Settings (env) used by the UI
`API_URI` (required; shown on dashboard), `APP_SECRET`, `ALLOWED_URIS`, `SESSION_EXPIRATION_ENABLED` (default true), `SESSION_INACTIVITY_LIMIT` (1800 s), `SESSION_LIFETIME_LIMIT` (86400 s), `API_ACCESS_TOKEN_PERIOD` (1800), `RACK_ATTACK_ALLOWED_SUBNETS`, git tag / latest sha (footer link, §3.3).

---------------------------------------------------------------------
## 2. Authentication (slices/authentication, Rodauth)

### 2.1 Data model (Postgres → SQLite)
* `user`: `id`, `status_id` (default 1; FK user_status), `name` text nullable, `email` citext NOT NULL **unique, case-insensitive**, CHECK email matches `^[^,;@ \r\n]+@[^,@; \r\n]+\.[^,@; \r\n]+$`, `settings` jsonb `{}`, `created_at`, `updated_at`.
* `user_status` seed: `1 Unverified`, `2 Verified`, `3 Closed`. (Rodauth constants: UNVERIFIED_ID=1, VERIFIED_ID=2.)
* `user_password_hash(id = user.id, password_hash text)` — **bcrypt** (`$2a$…`, cost 12 = BCrypt DEFAULT_COST in prod, cost 4 = MIN_COST in test env). Port: `bcrypt` crate, cost 12, must verify existing `$2a$/$2b$` hashes.
* `account(id,name unique,label,settings,…)` + `membership(account_id,user_id)` — a single account named `default` (label `Default`) is created/linked for every new user. UI never shows accounts.
* Rodauth support tables: `user_active_session_key(user_id,session_id,created_at,last_use)`, `user_authentication_audit_log(id,user_id,at,message,metadata)`, `user_jwt_refresh_key` (API JWT refresh; API spec), `user_remember_key(id,key,deadline default now+14d)`, `user_recovery_code(id,code)` (feature enabled but no MFA UI → ignore).

### 2.2 Rodauth config summary
Features: active_sessions, audit_logging, change_login, change_password, create_account, disallow_common_passwords, login, logout, remember, recovery_codes, jwt_refresh (API), session_expiration (if enabled). `accounts_table :user`, login column = `email`, `login_label "Email"`, `hmac_secret = APP_SECRET`, no password-confirmation field (`require_password_confirmation? false`), login confirmation not required (email logins), `already_logged_in { redirect "/" }` (visiting /login, /register while logged in → 302 `/`), `login_return_to_requested_location? true` (after login go back to the originally requested URL, else `/`), `logout_redirect "/"` (→ then `/` redirects to `/login` via auth gate), `after_login { remember_login }` i.e. every login sets a remember cookie (14 days, Rodauth `remember` cookie `_remember`; auto-logs-in a new session if session expired but cookie valid). Password rules (Rodauth defaults): min length **6**, max 72 bytes, must not be in the common-passwords list (`disallow_common_passwords`), email-format login validation. Templates for forms use `template_opts layout: nil` and the Hanami `slices/authentication/templates/layouts/app.html.erb` layout (§2.6).
`session_expiration`: inactivity timeout `SESSION_INACTIVITY_LIMIT`=1800 s, lifetime `SESSION_LIFETIME_LIMIT`=86400 s; on every Rodauth route (`check_session_expiration`) an expired session → logout + flash `Your session has expired, please login again` (Rodauth default) → redirect `/login`.

### 2.3 Routes (all unauthenticated except me/*)
| Method path | Rodauth feature | Notes |
|---|---|---|
| GET `/login` | login | form (§2.6). If logged in → 302 `/`. |
| POST `/login` | login | fields `login` (email), `password`, `_csrf`. Rate limited 5/min per login. |
| GET/POST `/logout` | logout | GET shows form with single button **Logout**; POST logs out (clears session, `Rodauth` active_sessions row) → flash notice `You have been logged out.` → 302 `/`. Menu link "Logout" is a plain link to GET `/logout`. |
| GET `/register`, POST `/register` | create_account | fields `name`, `login`, `password`. |
| GET/POST `/me/login` | change_login (requires login) | form "Login Update". |
| GET/POST `/me/password` | change_password (requires login) | form "Change Password". |
| GET/POST `/me/remember` | remember (requires login) | form "Remember Settings". |
| POST `/api/jwt` | jwt_refresh | API spec. |
Not linked from the Ruby menu: `/me/*` pages exist but are unreachable from nav (still routable; implement low priority).

### 2.4 Behavior
* **Login** POST success: audit log, `remember_login`, then check `account[:status_id] == 2 (Verified)`; if not → logout, flash alert `Your account requires verification before proceeding. Please contact administration for access.` → 302 `/login`. If verified: flash notice `You have been logged in.` → 302 to requested location or `/`.
* Login failure: re-render login (HTTP 401 per Rodauth json:false → 401) with flash alert `There was an error signing in.` and field error under the field: unknown email → `no matching login`; wrong password → `invalid password`; (Rodauth default texts). Field errors render as `<span class="error_message">…</span>` beneath the input, input gets `is-invalid`.
* **Register** POST: validations (Rodauth): email format (`invalid login, not a valid email address`), unique (`already an account with this login`), password ≥6 chars (`invalid password, does not meet requirements (minimum 6 characters)`), not common (`invalid password, matches commonly used password`), `name` required by HTML only (not validated server-side). On success the `after_create_account` hook: create/lookup account `default`; **first user ever (`user` table non-empty check is done after insert → `db[:user].one?` true only when exactly one row)** gets status 2 (Verified) else status 1 (Unverified); set `user.name = param name`; insert membership. If Unverified → logout, flash alert `Your account requires verification before proceeding. Please contact administration for access.`, redirect `/login`. If Verified (first user): logged in (Rodauth create_account auto-login when verify_account not enabled) with notice `Your account has been created` and redirect to login_redirect `/` (`create_account_redirect` default = login_redirect).
* Failed create: status 422, flash alert `There was an error creating your account`, field errors as above.
* **Admin gate** (every Hanami admin action, `before :authorize`): `rodauth.require_account`; if not logged in → `session[:login_redirect]` = current path(+query) [GET only], Rodauth flash alert **`Please log in to continue.`** copied to Hanami flash, 302 → `/login`. After auth `response[:current_user_id]` exposed (unused by templates).
* Unverified/closed users cannot log in; admin UI (Users page) sets status. A user whose status is changed to Closed(3) is not logged out of existing sessions (Ruby doesn't check status per request) — port may check per request (improvement; note).
* `Users` pages (§8) create users with bcrypt hash directly (no Rodauth); `email` is stored as given (citext → case-insensitive unique).

### 2.5 Flash bridging
Rodauth flash keys: `alert` (error) / `notice`. In the auth slice layout they are read from `flash[:alert]`/`flash[:notice]` of the shared Hanami flash (session `_flash`).

### 2.6 Auth pages markup (layout `slices/authentication/templates/layouts/app.html.erb`)
Layout differs from the app layout: `<html lang="en">`, same `<head>` metas but NOT htmx-config dynamic; `<meta name="htmx-config" content='{"selfRequestsOnly":true}'>`; links: icon salmon.svg, apple-touch-icon, manifest, stylesheet = auth slice bundle `app.css`, `<script src=app.js>` (auth slice js only imports CSS: settings, colors, view_transitions, defaults, layout, portal.css; NO htmx/Alpine). Body `class="site-page site-authentication"`:
```html
<header><a href="/" class="site-label"><img src=salmon.svg alt="Logo" width=30 height=30><h1 class="label">Terminus</h1></a></header>
<main class="site-body">
  [<div class="site-alert"><p>…</p></div>] [<div class="site-notice"><p>…</p></div>]
  <div class="content"><section class="panel"> …form… </section></div>
</main>
```
No footer, no menu. Title = `content_for :title` (empty for auth pages → `<title></title>`; keep a sensible title e.g. "Login | Terminus").
**Login** `<form method=post class="rodauth" role=form id="login-form"><h1 class="label">Login</h1>` + csrf hidden `_csrf` + Rodauth `login-field` (`<div class="form-group mb-3"><label for="login" class="form-label">Email</label><input type="email" name="login" id="login" value="" class="form-control" required autocomplete="email" maxlength=255>` + optional `<span class="error_message">`) + `password-field` (label "Password", `type=password name=password id=password autocomplete=current-password required class=form-control`) + `<input type="submit" class="btn btn-primary" value="Login">` then below form: link `Register` → `/register`.
**Register**: `h1.label "Register"`; fields: `Name` (`<input required type=text class=form-control name=name id=name>`), Email (login-field), Password (password-field, autocomplete new-password); submit `Create`.
**Change password** (`/me/password`): h1 "Change Password"; current Password field (change_password_requires_password? true by default), `New Password` (`id=new-password name=new-password type=password autocomplete=new-password`); submit `Save`. Success flash default `Your password has been changed` → redirect `/`.
**Change login** (`/me/login`): h1 "Login Update"; Email field + current password field; submit `Save`; success `Your login has been changed`.
**Remember** (`/me/remember`): h1 "Remember Settings"; radios `remember` = `remember` ("Remember Me"), `forget` ("Forget Me On This Browser"), `disable` ("Disable Remember Me On All Browsers"); submit `Save`.
**Logout**: single form, submit button `Logout` (class `btn btn-warning`).
CSS: `slices/authentication/assets/css/portal.css` (copy verbatim): centered panel max-width 20rem, orange pill submit (`--site-orange`).

---------------------------------------------------------------------
## 3. Layouts & shared chrome

### 3.1 App layout (`app/templates/layouts/app.html.erb`)
```html
<!DOCTYPE html><html lang="en"><head>
<meta name="viewport" content="width=device-width,initial-scale=1,shrink-to-fit=no">
<title>{content_for :title}</title>
<meta charset="utf-8"><meta name="description" content="A TRMNL server."><meta name="author" content="TRMNL">
<meta name="mobile-web-app-capable" content="yes"><meta name="apple-mobile-web-app-status-bar-style" content="black">
<meta name="view-transition" content="same-origin">
<meta name="htmx-config" content='{"defaultSwap":"outerHTML"}'>   <!-- htmx_defaults.to_json -->
<link title="Terminus: Icon" rel="icon" href="logos/salmon.svg" type="image/svg+xml">
<link title="Terminus: Apple Icon" rel="apple-touch-icon" href="logos/apple.png">
<link title="Terminus: Manifest" rel="manifest" href="manifest.webmanifest">
<link title="Terminus: Versions" rel="alternate" href="https://alchemists.io/feeds/projects/terminus.xml" type="application/atom+xml">
<link title="Terminus: Stylesheet" rel="stylesheet" href="app.css">
<script src="app.js" defer></script>
</head>
<body class="site-page">
<header class="site-header"> {shared/header} </header>
<main class="site-body"> {flash alert/notice} {yield} </main>
<footer class="site-footer"> {shared/footer} </footer>
</body></html>
```
`htmx-config` merges `content_for(:htmx_merge)` if a page sets it (no page in scope does). **`defaultSwap: outerHTML`**: IMPORTANT — all htmx requests without `hx-swap` replace the *target element itself* with the response's matching content (htmx 4). Combined with `hx-target="closest .bit-page"` and responses rendering `<section class="bit-page …">` the section is replaced in place. Pages the user lands on directly get the full layout.

### 3.2 htmx rendering rule (`htmx_layout`)
Every GET/POST/PUT page action calls `response.render view, layout: htmx_layout.call(request)`: if request header `HX-Request: true` → **no layout** (only the page template fragment, which starts with `shared/title` partial → emits `<title>` tag so htmx updates the title); otherwise layout `app`. Exceptions: Delete actions return empty body (`response.body = ""`, 200) and bulk-deletes render a fragment with `layout: false`; devices/logs index with search renders `layout: false`. Index actions use layout normally for non-search requests (even for htmx requests that are not from `input#search`: they send full layout!? Index: `if htmx.request?(env, :source, "input#search")` → render with `htmx_layout`; else render **with layout always**. Port: for index pages, render fragment when `HX-Request` header present (superset is fine since htmx 4 with `hx-target="closest .bit-page"` + `hx-select`? — ⚠ see quirk) ). Simplest correct port: fragment-vs-full decision = `HX-Request: true`; this is what 90 % of actions do. For index links in menu (plain `<a>` without hx attrs) requests are normal navigations → full page.
`shared/title` partial: sets `<title>` = `"<text> | Terminus"` (layout title) and when htmx request also emits `<title>…</title>` at the top of the fragment.

### 3.3 Header / nav (`shared/_header`) & footer
Header: `<a href="/" class="site-label"><img src=logos/salmon.svg alt=Logo width=30 height=30><h1 class="label">Terminus</h1></a>` then
```html
<nav class="site-navigation"><input type="checkbox" id="navigation-toggle" class="checkbox">
 <label for="navigation-toggle" class="label"><span class="toggle"></span></label>
 <ul class="site-menu"> <li class="item"><a href="PATH" class="link" [data-state="active"]>LABEL</a></li> … </ul></nav>
```
Items in order (label → path): Dashboard `/`, Designs `/designs`, Screens `/screens`, Playlists `/playlists`, Devices `/devices`, Models `/models`, Extensions `/extensions`, Firmware `/firmware`, Users `/users`, Logout `/logout`. `data-state="active"` when current request path == `/` and item is `/`, or (item path != `/` and request path **starts with** item path).
Footer: `<ul class="links"><li class="item">{git_link}</li></ul>` + second `<ul class="links">` of six icon links (30×30, lazy) each with `interestfor="tooltip-action-<id>"` and `class="link"` containing `<img class="icon" src=…>`: trmnl.com (`logos/black.svg`, tooltip id `trmnl`), https://help.usetrmnl.com (`icons/help.svg`, `help`), `/problem_details` (`icons/problem_details.svg`, `problem_details`), https://alchemists.io/feeds/projects/terminus.xml (`icons/syndication.svg`, `syndication`), https://www.youtube.com/playlist?list=PLrBM92erso_AFRIDfFGRMEJnEc3lki9Qb (`icons/youtube.svg`, `you_tube`), https://github.com/usetrmnl/terminus (`icons/git.svg`, `source`). Then tooltips (`<div id="tooltip-action-<id>" class="bit-tooltip-action" popover="hint">LABEL</div>`) labels: TRMNL(id trmnl), Help, Problem Details(id problem_details), Syndication, YouTube(id you_tube), Source.
`git_link`: if latest git short sha == sha of the newest tag → `<a class="link" href="https://alchemists.io/projects/terminus/versions/{tag}/">Version {tag}</a>` else `<a class="link" href="https://github.com/usetrmnl/terminus/commit/{sha}">Latest (ahead of {tag})</a>`. Port: embed `GIT_TAG`/`GIT_SHA` at build time (`env!`), render `Version {tag}` always when equal.

### 3.4 Shared partials (exact markup)
* **Tooltip** (`tooltip_action_content label:, id:`): `<div id="tooltip-action-{id||snake_case(label)}" class="bit-tooltip-action" popover="hint">{label}</div>`. Pages emit one per used action (Info, New, Search, Clear, View, Edit, Logs, Delete, Clone, Download, Mirror, Play, Bulk Import…). Triggers use `interestfor="tooltip-action-<name>"` (Interest Invokers; popover hint; polyfill-free — only Chromium; keep as is).
* **Popover trigger** (`popover_trigger_button tip:, target:, icon: :info, width/height default 15`): `<button type="button" class="bit-popover-trigger" interestfor="tooltip-action-{tip}" popovertarget="popover-{target}"><img src="icons/{icon}.svg" class="icon" width=W height=H loading=lazy></button>`; `tip` omitted → no interestfor attr. Screen variant (`shared/popovers/triggers/screen`): same button (classes default `bit-popover-trigger`) but content = yielded block (the screen thumbnail).
* **Popover content** (`popover_default_content name:, label:`): `<dialog id="popover-{name}" class="bit-popover-content" popover="auto"><button type="button" class="close" popovertarget="popover-{name}" popovertargetaction="hide" aria-label="Close dialog"><span aria-hidden="true">&times;</span><span class="screen_reader">Close</span></button><h1 class="label">{label}</h1>{body}</dialog>`.
* **Screen popover** (`popover_screen_content id:, label:, uri:, width=800, height=480`): `<dialog id="popover-screen-{id}" class="bit-popover-content bit-popover-screen" popover="auto"><figure><img src=URI alt=LABEL width=W height=H loading=lazy><figcaption>LABEL</figcaption></figure></dialog>`. Trigger target is `screen-{id}` (→ `popover-screen-{id}`).
* **shared/screen**: `<img src=URI alt="Screen" class="screen" width=250 height=150 loading=lazy>`.
* **shared/empty** (`message`): `<div class="bit-empty"><span class="icon"><img src="icons/lotus_flower.svg" width=150 height=150></span><p class="message">{message}</p></div>`.
* **form_field wrapper** (`scope :form_field key:, errors:`): `<div class="form-field[ error]" [x-… alpine attrs]>…<em class="message">{errors[key] joined as sentence}</em></div>`; `error` class + `<em>` only when errors[key] non-empty. Sentence joining: `a`, `a and b`, `a, b, and c`.
* **visibility_button** (password/secret reveal): `<button type="button" class="action-end" x-on:click="show = !show"><img src=icons/eye.svg alt=Show width=25 height=25 x-show="!show"><img src=icons/eye-disabled.svg alt=Hide … x-show="show"></button>`; used inside `<div class="input-group" x-data="{ show: false }">` with the input `x-bind:type="show ? 'text' : 'password'"`, class `value value-cap`.
* **toggle bars**: radios `<div class="bit-toggle-bar">` of `<label class="bit-toggle-button"><input type=radio name=NAME value=V class="bit-toggle-input" x-model="MODEL"><span class="bit-toggle-text">LABEL</span></label>`; checkboxes the same with `<input type=checkbox name="{collection}[{key}][]" value=V class="bit-toggle-input" [checked]>` (checked if value ∈ stored array or submitted array).
* **Actions** (`shared/actions/*`, each icon 25×25 inside link class `action bit-tooltip-trigger`, `interestfor=tooltip-action-<x>`):
  * view: `<a href=PATH class="action bit-tooltip-trigger" interestfor="tooltip-action-view" hx-get=PATH hx-target="closest .bit-page" hx-push-url="true"><img src=icons/eye.svg alt=View class=icon …></a>`; edit identical with `icons/edit.svg`, tooltip `edit`; logs/clone/play/download: plain link (no htmx; icons `log.svg`,`clone.svg`,`play.svg`,`download.svg`; download link has `download=NAME` and renders only if path && name); mirror: htmx get with `target` local (icon `mirror.svg`).
  * new: `<a href=PATH class="bit-button-new bit-tooltip-trigger" interestfor="tooltip-action-new" hx-get=PATH hx-trigger="click, keyup[ctrlKey&&key=='n'] from:body" hx-target="closest .bit-page" hx-push-url="true"><img src=icons/plus.svg alt=New class=icon width=25 height=25></a>`.
  * save (inside a form): `<input type=submit value="Save" class="bit-button-accept" hx-{post|put}="PATH" hx-trigger="click, keyup[ctrlKey&&key=='s'] from:body" hx-target="closest .bit-page" hx-disable="this"(= disable button while in flight) hx-push-url="true">`.
  * delete: `<form action=PATH method=post hx-delete=PATH hx-confirm="Are you sure you want to delete this {subject}?" hx-target="closest .bit-card" hx-swap="swap:0.3s"><hidden _method=delete,_csrf_token><button type=submit class="action bit-button-delete bit-tooltip-action-trigger" interestfor=tooltip-action-delete><img src=icons/trash.svg alt=Delete class=icon width=25 height=25></button></form>` — the 200 empty response with outerHTML swap removes the card (0.3 s settle for the htmx-remove/slide animation extension). Overrides: `confirm`, `target`, `label`, `class`.
  * search: `<search><form action=PATH method=get class="bit-form"><div class="input-group"><input id="search" name="query" class="value value-cap" tabindex=1 hx-get=PATH hx-trigger="search, keyup delay:200ms changed" hx-select=".bit-gallery" hx-target="next .bit-gallery" hx-push-url="true" hx-indicator=".bit-loader"> <a href=PATH class="action bit-tooltip-trigger" tabindex=2 interestfor=tooltip-action-clear><img icons/cancel.svg alt=Clear w25></a><button type=submit class="action-end bit-tooltip-trigger" tabindex=3 interestfor=tooltip-action-search><img icons/search.svg alt=Search></button></div></form><div class="bit-loader htmx-indicator"></div></search>` (value of input is NOT prefilled with the query in the Ruby template — quirk; port may prefill).
* **Breadcrumb header**: `<header class="bit-header"><ul class="bit-breadcrumbs"><li class="bit-breadcrumb"><a class="link" href=…>Parent</a></li> … <li class="bit-breadcrumb">Current</li></ul>[<div class="bit-actions">…</div>]</header>`.
* **Index page skeleton**: `<section class="bit-page page-X"><header class="bit-header"><h1 class="label">Title {info popover trigger 20×20, tip info, target overview}</h1><div class="bit-actions">{search}{new}</div></header>{overview popover}{ul.bit-gallery of li.bit-card.X … | div.bit-gallery > shared/empty}{tooltips}</section>`. The Overview popover always has: description paragraph, `<h2 class="label">Search</h2><p>You can fuzzy search by <field> using partial or full <field>.</p>` (when searchable), `<h2 class="label">Keyboard Shortcuts</h2><ul><li><kbd>CONTROL + n</kbd>: New <x>.</li><li><kbd>CONTROL + s</kbd>: Save <x> (when within form).</li></ul>`.
* **Form page skeleton** (new/edit): `<section class="bit-page page-X"><header class="bit-header"><ul class="bit-breadcrumbs">…</ul></header><div class="bit-body"><div class="bit-card X"><h1 class="label">New X</h1><form action=… method=post class="bit-form">{fields}<div class="form-actions">{save}{cancel link class "bit-button-decline"}</div></form></div></div>{tooltip Info}</section>`; edit-cancel link carries `hx-get=<show path> hx-trigger=click hx-target="closest .bit-page" hx-push-url="true"`; new-cancel is a plain link to index.
* **Show page skeleton**: breadcrumbs + `<div class="bit-body"><div class="bit-card X"><h2 class="label">{label}</h2>…<div class="actions">{edit/logs…}</div><dl class="bit-definition-list"><dt class="key">K {popover trigger}</dt><dd class="value">V</dd>…</dl></div></div>`.
* **Booleans** (`boolean helper`): `<span class="bit-text-green">true</span>` / `<span class="bit-text-red">false</span>`.
* **Secrets** (`dd.value.bit-secret`): masked via CSS (`secrets.css`), revealed on hover/focus.

### 3.5 Value formatting helpers
`human_at(t)` → `strftime "%B %d %Y at %I:%M %p"` e.g. `March 04 2025 at 09:05 PM` (blank if nil); `human_time(t)` → `%I:%M %p`; `size(bytes)` → 1024-based, units `B KB MB GB TB`, rounded to 2 decimals, e.g. `1.5 KB`, `512 B`→`512.0 B`; `pluralize(word, suffix, count)` → `"3 models"`/`"1 model"`; form `field_for(key, submitted_fields, record)`: when a form is re-rendered after errors show submitted value if key has an error else the record's value; Time values in inputs → `%Y-%m-%dT%H:%M` (datetime-local) and SQL time → `%H:%M:%S`; keys with prefix `formatted_` read the record attribute of that name. `select_options_for(records, key_map)` builds `[[ "Select...", "" ], [label,id]…]` with `Select...` default first option; `default_option(records, label)` picks the preselected option by label (else "Select..."). All times are server-local `Time` (UTC in container).

---------------------------------------------------------------------
## 4. Dashboard — `GET /` (route `root`) auth required
Loads: `api_uri` (settings), `firmware` = latest firmware (`firmware_repository.latest` — highest version by semantic order), `ip_addresses` = host IPv4 interfaces whose name matches `^(en|wl|eth)` excluding loopback, counts of design(screen_template), device, extension, firmware, model, playlist, screen, user.
Renders (title `Dashboard`): `<section class="page-dashboard"><header class="bit-header"><h1 class="label">Dashboard</h1></header><div class="column">` then
1. `div.widgets`: `fieldset.box` legend.label "IP Addresses" + info popover trigger (20×20, tip info, target ip_addresses) → `ul.list` of `<li class="bit-secret">{ip} (wireless|wired)</li>` (kind = `wireless` if interface name == `en0` else `wired`) then `<li class="bit-secret">{API_URI} (API)</li>`; `fieldset.box` legend "Firmware" (+popover `firmware`) → `ul.list`: if firmware: `<li><a href=/firmware>{version}</a>: Latest.</li>`; `<li><a href="https://trmnl.com/flash">Flash</a>: A flashing tool.</li>`; `<li><a href="https://tailor.trmnl.com">Tailor</a>: A branding tool.</li>`.
2. `div.widgets`: `fieldset.box` legend "Tools" (+popover `tools`) → `<li><a href="https://trmnl.com/wifi-troubleshoot">WiFi Troubleshoot</a>: Diagnose common network issues.</li>`.
3. `div.widgets` eight `fieldset.box`: `<legend class="label bit-text-center">Designs|Devices|Extensions|Firmware|Models|Playlists|Screens|Users</legend><p class="number"><a href=INDEXPATH>COUNT</a></p>` (paths `/designs /devices /extensions /firmware /models /playlists /screens /users`).
Tooltip `Info`; popovers (ids `ip_addresses`,`firmware`,`tools`) text in ERB `dashboard/_popovers.html.erb` (copy verbatim).

## 5. Problem Details — `GET /problem_details` auth required
Static page (title `Problem Details`): `<section class="page-problem_details"><header class="bit-header"><h1>Problem Details</h1></header><p class="introduction">…</p>` + `<details name="details"><summary id="ANCHOR" class="summary">Title</summary>…</details>` for anchors api_key, device_id, device_payload, device_setup, duplicate_value, extension_exchange, firmware_payload, invalid_enum, invalid_foreign_key, invalid_numeric, log_payload, model_payload, playlist_payload, screen_payload. **Copy `app/templates/problem_details/index.html.erb` verbatim** (API errors link to `/problem_details#<anchor>`).

## 6. Health — `GET /up` (no auth, own slice)
200 with HTML: layout `<html lang=en><head>…title "Health | Terminus", favicons</head><body><main style="background-color: green; height: 100vh;"></main></body></html>`; on any exception → status 503 with `background-color: red`. No DB check beyond exceptions in handler (none) → effectively always green. Port: same HTML; optionally 503 if DB ping fails. Not rate limited by auth.

## 7. Devices
(Sections 7–11 continue below; see end-of-file TODO markers if any.)
