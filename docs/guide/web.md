# Web games

HTML and Unity WebGL builds. There is no package to download. When a player presses **Play**,
the Curated launcher opens the game and adds `window.Curated`. Call that object from the page.

Use launcher **1.12.0** or newer. Older launchers cannot start a web build.

## Ship the build

1. Upload a static build with [Content Builder](./content-builder). Put `index.html` at the top
   of the folder you upload, or in a subfolder if the launch option points at that file.
2. In [Game Build > Installation](/admin/game-build/installation), add a launch option for each
   operating system you ship. Set **Executable** to `index.html`, or to the HTML file's path
   relative to the install folder, such as `web/index.html`.
3. On Windows, **Executable** must end in `.exe` or `.html`.
4. Set the build live, then start it from the Curated launcher. Opening `index.html` in a normal
   browser does not add `window.Curated`.

If **Executable** is empty and the install folder has `index.html` at the top, with no native
program beside it, Play still starts that page.

A depot set to **Any OS** can serve the same web build on Windows, macOS, and Linux.

## Sign in and check ownership

Wait until the page has loaded, then call `initFromLauncher` with your app id:

```js
async function startCurated() {
  if (!window.Curated) {
    // Started outside the Curated launcher.
    return;
  }
  const result = await Curated.initFromLauncher(1002);
  if (!result.ok) {
    // result.error: app_mismatch, not_entitled, session_invalid, network_error, hub_error
    return;
  }
  const { username, curatedId, gameLanguage } = Curated.session;
  console.log("Signed in as", username, curatedId, gameLanguage);
}
```

`Curated.session` holds `appId`, `userId`, `curatedId`, `username`, `language`, `gameLanguage`,
and `entitlement` after a successful init. `language` is the launcher's original value. Use
`gameLanguage`, or [`getCurrentGameLanguage()`](./game-language).

`Curated.checkEntitlement()` re-checks ownership during a long session.

## Achievements and stats

Define the names in [Game Build > Achievements and Stats](/admin/game-build/achievements-stats).

```js
await Curated.unlockAchievement("win_level_1");
await Curated.refreshStats();
await Curated.setStat("CardsCreated", 10);
await Curated.incrementStat("CardsCreated", 1);
```

Unlocking is idempotent. The result reports whether the achievement newly unlocked. Newly
unlocked achievements notify the launcher overlay, so do not draw your own Curated toast.

See [Achievements and stats](./achievements-stats).

## Other features

- `Curated.getCurrentGameLanguage()` reads the [game language](./game-language).
- `Curated.getOpenIdIdToken()` mints an [OpenID Connect](./openid) ID token. Pass that token
  only to your OpenID Connect consumer. Never log it.
- `Curated.authorizeTxn(orderId, transId)` asks the launcher to confirm an order your game
  server already created. See [In-app purchases / Microtransactions](./purchases).

Friends and presence are not part of `window.Curated`.

## Cloud Save

The launcher keeps the page's `localStorage` with the install. Turn Cloud Save on in
[Game Build > Cloud Save](/admin/game-build/cloud-save). The launcher then syncs that save when
the player starts the game and when the game exits. The game does not call the SDK for it.
Writing `localStorage` is enough.

## Unity WebGL

A Unity WebGL export is a web build. Ship the export folder, point **Executable** at its
`index.html`, and call `window.Curated` from a `.jslib` plugin or from page script. Do not use
`Curated.Sdk.dll` in a WebGL player. That assembly is excluded from WebGL builds.
