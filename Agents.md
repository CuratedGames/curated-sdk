# Agents.md: Curated SDK and Content Builder

Guide for coding agents and developers integrating a game with Curated. The full docs are at
[docs.curated.games](https://docs.curated.games) (built from [`docs/`](docs)).

This repository is source-available under the [Curated SDK License](LICENSE.md) (not open source).
Download packages from this repository's **Releases** (not nuget.org).

| Piece | Path / download |
|-------|-----------------|
| Launch contract v1 (all engines) | [`contracts/`](contracts): spec, OpenAPI subset, conformance fixture |
| Unity package | [`engines/unity/com.curatedgames.sdk`](engines/unity/com.curatedgames.sdk): add via Git URL (see below); Releases also ship `com.curatedgames.sdk-<version>.tgz` |
| Godot 4 addon | [`engines/godot`](engines/godot): Releases ship `curated-godot-<version>.zip` |
| Unreal Engine 5 plugin | [`engines/unreal`](engines/unreal): Releases ship `curated-unreal-<version>.zip` |
| RPG Maker MZ / MV plugin | [`engines/rpgmaker`](engines/rpgmaker): Releases ship `CuratedSDK.js` |
| Web (HTML / Unity WebGL) | No package. The launcher injects `window.Curated`. Guide: [`docs/guide/web.md`](docs/guide/web.md) |
| C# SDK (.NET, Unity, Godot C#) | [`Curated.Sdk/`](Curated.Sdk): Releases ship DLL, Unity zip, and `.nupkg` |
| Content Builder CLI | [`tooling/content-builder/`](tooling/content-builder): Windows-first depot upload tool |
| License | [LICENSE.md](LICENSE.md) (Curated SDK License) |

---

## 1. Launch contract (read first)

The Curated launcher starts games with environment variables defined in
[contracts/launch-contract.md](contracts/launch-contract.md):

| Variable | Example | Notes |
|----------|---------|-------|
| `CURATED_LAUNCHER` | `1` | Present only when started by Curated |
| `CURATED_CONTRACT_VERSION` | `1` | Reject only below `MinCompatibleContractVersion` (or invalid); newer stays OK |
| `CURATED_APP_ID` | `1002` | Must equal the game's own app id |
| `CURATED_SESSION_TOKEN` | (secret) | Bearer token scoped to this game (12 h max). Never log, persist, or forward it |
| `CURATED_API_BASE` | `https://api.curated.games` | Only destination for the token |
| `CURATED_USER_ID`, `CURATED_USERNAME` | | Display hints; trust `/auth/me` instead |
| `CURATED_LANGUAGE` | `en`, `es`, `it` | Launcher client language; read it with `GetCurrentGameLanguage` |
| `CURATED_OVERLAY_ENDPOINT` / `CURATED_OVERLAY_TOKEN` | `127.0.0.1:<port>` + secret | Optional overlay IPC. Achievement toasts, in-game purchase handoff, and `CuratedClient.OpenStoreOverlay` |

Startup: `GET /auth/me` (session valid?) then `GET /library` (owns `app_id`?). Each binding
returns a session or one error code: `not_launched_by_curated`, `unsupported_contract_version`,
`app_mismatch`, `session_invalid`, `not_entitled`, `network_error`, `hub_error`.

Optional after `/auth/me`: `POST /auth/openid/id-token` mints a short-lived RS256 ID token
(`id_token`) for the game's own OpenID Connect provider (Unity provider name `oidc-curated`,
audience `curated-app-{app_id}`). C# / Unity: `CuratedClient.GetOpenIdIdTokenAsync()` /
`CuratedUnity.GetOpenIdIdTokenAsync()`. HTTP 401 is `session_invalid`; empty or missing
`id_token` is `hub_error`. Keep `CURATED_SESSION_TOKEN` on `CURATED_API_BASE` only; the ID token
may go to Unity Authentication and nowhere else. Never log either secret.

Game language: call the binding's `GetCurrentGameLanguage` (C#
`CuratedClient.GetCurrentGameLanguage()`, Godot `Curated.get_current_game_language()`, Unreal
`UCuratedSubsystem::GetCurrentGameLanguage()`, RPG Maker `Curated.getCurrentGameLanguage()`). It
returns a lowercase Curated code (`en`, `es`, `it`, `pt-br`, ...) that matches depot languages, and
`en` outside the launcher. For Steam language API names when porting, see
[Migrating from Steam](#migrating-from-steam).

Player launch options from the launcher (Properties > General > Launch options) arrive as
ordinary command-line arguments. Credentials are never on the command line.

### Rules for agents

- Use the official binding for the game's engine. Only implement the contract by hand for
  engines without one, and run every case in `contracts/fixtures/conformance.v1.json`.
- Never print, log, persist, or send `CURATED_SESSION_TOKEN` anywhere except `CURATED_API_BASE`.
- An OpenID `id_token` from `GetOpenIdIdTokenAsync` may be passed only to the game's OpenID
  Connect caller (for example Unity `SignInWithOpenIdConnectAsync` / `LinkWithOpenIdConnectAsync`
  with provider `oidc-curated`). Never log it; never put it in the environment.
- Keep Curated out of dedicated server builds (see each engine below).
- If the game also ships on other storefronts, keep their code behind existing compile flags
  and add Curated in parallel.

---

## 2. Unity

1. Add the package from this repository with a Git URL. In `Packages/manifest.json`:

```json
"com.curatedgames.sdk": "https://github.com/CuratedGames/curated-sdk.git?path=/engines/unity/com.curatedgames.sdk#v1.11.1"
```

Replace `v1.11.1` with a release tag, `main`, or a commit SHA. Or use
**Window > Package Manager > + > Add package from git URL…** with the same URL.
Use **v1.3.1 or newer** (or `main`). Older tags such as `v1.3.0` still have the previous
folder name `games.curated.sdk` and fail with a pathspec error.

Optional offline install: download `com.curatedgames.sdk-<version>.tgz` from Releases, then
**Add package from tarball…**, or `"com.curatedgames.sdk": "file:<path>.tgz"`.

2. Add **Curated Launcher Bootstrap** to the first scene (set app id), or call:

```csharp
#if !UNITY_SERVER && !UNITY_WEBGL
using Curated.Sdk;
using Curated.Unity;

try
{
    CuratedSession session = await CuratedUnity.InitFromLauncherAsync(1002);
}
catch (CuratedLaunchException e)
{
    Debug.LogWarning($"Curated: {e.Code}");
    Application.Quit();
}
#endif
```

In the Unity Editor, `InitFromLauncherAsync` sends `editor_attach` to a running Curated launcher
with the signed-in account, even when the launcher did not start Unity and `CURATED_LAUNCHER`
is unset. On success the launcher draws its overlay on the Game view, which is the purchase and
achievement UI, and the call does not return `not_launched_by_curated`. Leaving play mode cancels
a purchase that session started. Player builds still
return `not_launched_by_curated`. Do not reimplement that connection in the game.

Dedicated server and WebGL: `Curated.Sdk.dll` and the `Curated.Unity` assembly carry the define
constraint `!UNITY_SERVER` and exclude WebGL. Reference `Curated.Unity` only from assemblies with
the same constraints, or wrap calls in `#if !UNITY_SERVER && !UNITY_WEBGL`.

Older projects can still drop `Curated.Sdk.dll` from `Curated.Sdk.unity.zip` into
`Assets/Plugins/Curated.Sdk/`; set its define constraint to `!UNITY_SERVER` in the importer.

## 3. Godot 4

1. Unzip `curated-godot-<version>.zip` into the project root (`res://addons/curated/`).
2. Enable **Curated SDK** in **Project Settings > Plugins** (adds the `Curated` autoload).

```gdscript
var result: Dictionary = await Curated.init_from_launcher(1002)
if not result.ok:
	get_tree().quit()
```

`Curated.unlock_achievement("BOSS_1")` and `Curated.check_entitlement()` are also available.
The addon is inert in exports with the `dedicated_server` feature. Godot C# projects may
reference `Curated.Sdk.dll` for friends, presence, and the store overlay. Cloud Save is synced by the launcher.

## 4. Unreal Engine 5

1. Unzip `curated-unreal-<version>.zip` into `<Project>/Plugins/`.
2. In the game module's `Build.cs`, depend on `CuratedSDK` only when
   `Target.Type != TargetType.Server` and define `WITH_CURATED` accordingly (the plugin module
   denies `Server` targets).
3. `GetGameInstance()->GetSubsystem<UCuratedSubsystem>()`: bind `OnLaunchCompleted`, call
   `InitFromLauncher(1002)`. Blueprint nodes have the same names.

## 5. RPG Maker MZ / MV

Copy `CuratedSDK.js` into `js/plugins/`, add it in the Plugin Manager, and set **Curated app id**.
The title screen waits for the ownership check. Unlock achievements with the
**Unlock achievement** plugin command or `Curated.unlockAchievement("BOSS_1")`.

## 6. Web games

Ship a static build with `index.html`. In admin **Game Build > Installation**, set **Executable**
to `index.html` for each operating system. Play from launcher 1.12.0 or newer. The page calls
`window.Curated`:

```js
const result = await Curated.initFromLauncher(1002);
if (!result.ok) return;
await Curated.unlockAchievement("win_level_1");
```

`Curated` also has `checkEntitlement`, `getCurrentGameLanguage`, `refreshStats`, `setStat`,
`incrementStat`, `getOpenIdIdToken`, and `authorizeTxn`. Cloud Save still runs in the launcher.
Browser `localStorage` is kept with the install. See [`docs/guide/web.md`](docs/guide/web.md).

## 7. C# features (Achievements, stats, friends, presence, OpenID, purchases, store overlay)

After `InitFromLauncherAsync` (or `CuratedClient.Init` / `InitAsync` when you already have a
session). Every init path verifies ownership; game-scoped APIs require `CuratedClient.IsEntitled`:

```csharp
await Achievements.RefreshAsync();
await new Achievement("win_level_1").TriggerAsync();
// Newly unlocked achievements notify the Curated launcher overlay (CURATED_OVERLAY_*);
// do not build a separate in-game Curated toast.

await Stats.RefreshAsync();
Stats.SetStat("CardsCreated", 10);   // local (Steam-style)
await Stats.StoreStatsAsync();       // POST /games/app/{id}/stats/store
// Or: await Stats.SetStatAsync("CardsCreated", 10);
// Or: await Stats.IncrementStatAsync("CardsCreated", 1);

foreach (var friend in await Friends.GetFriendsAsync()) { /* friend.Name, friend.IsOnline */ }
await Presence.SetAsync("in_game", "Level 3");
await Presence.HeartbeatAsync();

// In-game purchase. InitTxn and FinalizeTxn stay on the game server (publisher key).
// The client asks the Curated launcher overlay.
// Outside the launcher the status is Error. The client does not POST.
MicroTxnAuthorization purchase = await MicroTxn.AuthorizeAsync(938473, 374839);
// purchase.Status is Authorized, Denied, or Error. Same call: Godot authorize_txn,
// Unreal AuthorizeTxn, RPG Maker authorizeTxn.

// Open a published Curated store page in the launcher overlay.
// Unity: CuratedUnity.OpenStoreOverlay(appId, flag). Same flags.
CuratedClient.OpenStoreOverlay(1002, OverlayToStoreFlag.None);
CuratedClient.OpenStoreOverlay(1002, OverlayToStoreFlag.AddToCart);
CuratedClient.OpenStoreOverlay(1002, OverlayToStoreFlag.AddToCartAndShow);
// Published but not released: CuratedException.Message is
// "Add to cart is only available for released or preorderable apps. This store page is published but not released. Use OverlayToStoreFlag.None."

// Optional: Unity Authentication (or another OIDC consumer). Never log the token.
string idToken = await CuratedClient.GetOpenIdIdTokenAsync();
// AuthenticationService.Instance.SignInWithOpenIdConnectAsync("oidc-curated", idToken);

string language = CuratedClient.GetCurrentGameLanguage(); // "en", "es", "it", ...

CuratedClient.Shutdown(); // on quit
```

`CuratedSession` exposes `UserId`, `CuratedId` (public 17-digit player id), `Username`, and
`Entitlement`. Define achievement and stat API names in the admin Achievements and Stats tools.
Configure Cloud Save path patterns in the Cloud Save tool. The launcher syncs them on launch and on exit and keeps the newer file. A game does not call the SDK.

### Smoke checklist

- [ ] In the launcher, set Library > game > Properties > General > Game executable to your build
- [ ] Start from the Curated launcher: session returned with the right username
- [ ] Start the exe directly: `not_launched_by_curated`
- [ ] Account without the game: `not_entitled`
- [ ] Launch options from Properties > General reach the game's arguments
- [ ] Switch the launcher language (account main language) and relaunch: `GetCurrentGameLanguage` follows it; started directly it returns `en`
- [ ] Unlock one test achievement
- [ ] SetStat + StoreStats (or SetStatAsync) for one client-writable stat
- [ ] Dedicated server build contains no Curated code
- [ ] Shutdown on quit without hanging

---

## 8. Content Builder CLI (depot upload)

Canonical folder: [`tooling/content-builder`](tooling/content-builder). Binary name: `curated-content-builder`.

### Build or download

```bat
cd tooling\content-builder
cargo build --release
```

Or take the Windows artifact from this repository's Releases.

### Login (email or username + password)

Caches a session token under `%USERPROFILE%\.curated\credentials.json` (Unix: `~/.curated/credentials.json`). Later commands auto-authenticate from that file.

```bat
curated-content-builder.exe login --login you@studio.com
curated-content-builder.exe login --username studio_dev --password "..."
curated-content-builder.exe whoami
```

Omit `--password` to type it at a prompt. In bash, `!` inside double quotes is history expansion and never reaches the program. Single-quote that password, or use the prompt.

`--email` works as an alias of `--login`. Override API origin with `--api-base` / `CURATED_API_BASE`.

### List depots

Only apps owned by the signed-in developer are allowed.

```bat
curated-content-builder.exe list-depots --app-id 1000
```

### Upload

```bat
curated-content-builder.exe upload ^
  --app-id 1000 ^
  --depot-id 1000_00 ^
  --content C:\game\content ^
  --version 1.2.3
```

`--depot-id` takes the depot ID `<app_id>_<NN>` from `list-depots` or admin Game Build > Depots
(`1000_00` is the base depot, the default when the flag is omitted). The builder checks the
format before uploading; depot keys such as `content` are rejected.

Or use a script (see `tooling/content-builder/examples/simple_app_build.toml`):

```bat
curated-content-builder.exe upload --script scripts\simple_app_build.toml
```

Ownership is checked via the API before upload. Non-owned apps are rejected. After upload, use admin **Game Build** to mark clean and set Default/Beta live.

### Logout

```bat
curated-content-builder.exe logout
```

---

## Migrating from Steam

Curated language codes are short tags (`en`, `es`, `it`, `pt-br`). Steam's client API uses
different names (`english`, `spanish`, `italian`, `brazilian`, …). When porting code that expects
Steam language names, use the Steam-name helpers instead of a private mapping table:

| Binding | Method |
|---------|--------|
| .NET / Unity | `CuratedClient.GetCurrentGameLanguageSteamApiName()` |
| Godot | `Curated.get_current_game_language_steam_api_name()` |
| Unreal | `UCuratedSubsystem::GetCurrentGameLanguageSteamApiName()` |
| RPG Maker | `Curated.getCurrentGameLanguageSteamApiName()` |

C# helpers: `GameLanguages.ToSteamApiName` / `GameLanguages.FromSteamApiName`. Keep Steam (or other
storefront) code behind existing compile flags and add Curated in parallel.

---

## Keeping docs.curated.games in sync (for agents changing this repo)

The site in `docs/` is checked by CI, so drift fails the build instead of shipping:

- **New or changed public API** in any binding (`Curated.Sdk/*.cs`, Unity `Runtime/*.cs`,
  `curated.gd`, Unreal `Public/*.h`, `CuratedSDK.js`): run
  `python3 scripts/check-public-api.py --write`, replace every `TODO` in
  `contracts/public-api.v1.json` with a one-line description, and update the guide in
  `docs/guide/` if behavior changed. The API reference pages are generated from the manifest.
- **New or changed Content Builder flag** (`tooling/content-builder/src/main.rs`) or build script
  field (`src/config.rs`): give it a `///` doc comment (it becomes the reference text) and update
  `docs/guide/content-builder.md`.
- A PR that changes either without touching `docs/` or the manifest fails `Docs required`. Add
  the `docs-not-needed` label only when there is truly nothing to document.
- **Never write a version number** in `docs/`. Use `%SDK_VERSION%` or `%SDK_TAG%`.
- **Code samples** come from files CI runs: C# from `Curated.Sdk.Tests/DocsSnippetsTests.cs`,
  RPG Maker from `engines/rpgmaker/CuratedSDK.test.mjs`, the build script from
  `tooling/content-builder/examples/simple_app_build.toml`. Add a `#region name` there and import
  it with `<<< @/../path#name{lang}`. Godot and Unreal samples are inline and not compiled.
- **Admin guides** (`docs/admin/`): write UI labels in **bold**, exactly as the admin shows them,
  one per bold span (`A > B` paths are checked per segment). CuratedGames/curated checks every
  bold label against `apps/admin` and fails when one disappears.
- **Brand** (fonts, colors, logo, icons): all values are in `docs/.vitepress/theme/brand.css` and
  `docs/public/brand`, copied from the store. Do not hand-edit the `--curated-*` tokens or the
  brand files; CuratedGames/curated CI compares them with the store and its `--write` mode updates them.
- Never use em dashes in docs, comments, or commit messages.

