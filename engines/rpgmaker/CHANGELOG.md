# Changelog

All notable changes to the Curated SDK RPG Maker plugin are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Generated from the repository root `CHANGELOG.md`: engine-specific and shared SDK
entries are kept; Content Builder and other tooling-only notes are omitted unless
they affect this package.

## [Unreleased]

## [1.11.0] - 2026-12-09

### Removed

- C# SDK: `Cloud.SyncOnLaunchAsync`, `Cloud.SyncOnQuitAsync`, and `CloudSyncResult` are removed. The Curated launcher syncs Cloud Save on launch and on exit. A game does not call the SDK. Rebuilt Unity `Plugins/Curated.Sdk.dll`.

## [1.10.3] - 2026-11-24

### Changed

- Legal owner is ABELA Corp, 8 The Green, Ste A, Dover, DE 19901, USA.

## [1.10.0] - 2026-11-05

### Changed

- C# SDK: `OpenStoreOverlay` moved from `Friends` to `CuratedClient.OpenStoreOverlay(long appId, OverlayToStoreFlag flag)`. Unity calls `CuratedUnity.OpenStoreOverlay(appId, flag)`. `OverlayToStoreFlag` is unchanged (`None` = 0, `AddToCart` = 1, `AddToCartAndShow` = 2). The overlay line and the launcher error text are unchanged.

## [1.9.0] - 2026-11-04

### Added

- C# SDK: `Friends.OpenStoreOverlay(long appId, OverlayToStoreFlag flag)` opens a published Curated store page in the launcher overlay (`CURATED_OVERLAY_ENDPOINT` / `CURATED_OVERLAY_TOKEN`). The Unity Editor attach path uses the same overlay channel. `OverlayToStoreFlag.None` opens the page with no cart action. `AddToCart` and `AddToCartAndShow` add a released or preorderable app to the cart, and `AddToCartAndShow` then shows the cart. The launcher answers on the same connection. Failures throw `CuratedException` with the launcher's English message.

## [1.8.0] - 2026-11-03

### Changed

- In-game purchase confirmation no longer takes a decision from the game. Unity `MicroTxn.AuthorizeAsync`, Godot `authorize_txn`, Unreal `AuthorizeTxn`, and RPG Maker `authorizeTxn` take the order id and transaction id, and the launcher overlay collects the decision. InitTxn no longer reads `language` or `format`.

## [1.7.1] - 2026-11-03

### Changed

- Document that InitTxn accepts one listed currency and converts it into the player's wallet currency. The launcher overlay confirms that converted reserve.

## [1.7.0] - 2026-11-02

### Changed

- In-game purchases in every engine binding (`MicroTxn.AuthorizeAsync`, Godot `authorize_txn`, Unreal `AuthorizeTxn`, and RPG Maker `authorizeTxn`) ask the Curated launcher overlay (`CURATED_OVERLAY_ENDPOINT` / `CURATED_OVERLAY_TOKEN`) and map `microtxn_purchase_result` status to authorized, denied, or error. The client's `authorized` argument is ignored. Outside the launcher the call returns error and does not POST the player's boolean. The launcher calls AuthorizeTxn on the live or sandbox path.

## [1.6.0] - 2026-11-02

### Added

- Player in-game purchase authorization in every engine binding (`MicroTxn.AuthorizeAsync`): begin authorization for an `orderid` / `transid` the game server created, and report authorized, denied, or error. The client calls `POST /ICuratedMicroTxn/AuthorizeTxn/v1/` with the player session. The publisher key is never sent.

## [1.5.0] - 2026-10-27

### Added

- Overlay toast notify on newly unlocked achievements (`CURATED_OVERLAY_ENDPOINT` / `CURATED_OVERLAY_TOKEN`): C# SDK, Godot, Unreal, and RPG Maker. Unlock API toast fields (`display_name`, `description`, `icon_achieved_uri`, `global_unlock_percent`).

## [1.4.1] - 2026-10-27

### Fixed

- Launch contract handshake accepts newer launcher contract versions at or above `MinCompatibleContractVersion` instead of rejecting anything above the SDK's known max. Shipped games keep working after launcher upgrades when their used features remain available. `unsupported_contract_version` now means below-minimum or invalid only.

## [1.4.0] - 2026-10-27

### Added

- Player Stats client (`Stats.GetStat` / `SetStat` / `StoreStatsAsync`, plus immediate set/increment) matching the game-session stats API ([#10](https://github.com/CuratedGames/curated-sdk/pull/10))
- `CuratedClient.InitAsync` and `CuratedClient.IsEntitled`; every Init path verifies session ownership
- Stats and OpenID helpers on Godot, Unreal, and RPG Maker bindings (fail closed until `init_from_launcher` / `InitFromLauncher` succeeds)
- Unit tests for the entitlement fail-closed gate

### Changed

- `CuratedClient.Init(appId, token)` now verifies ownership (same as `InitFromLauncherAsync`) and leaves Curated shut down with `not_entitled` / `session_invalid` on failure (previously it only stored the token)
- Game-scoped APIs (achievements, stats, Cloud Save, friends, presence, OpenID) require a successful ownership check

## [1.2.0] - 2026-10-25

### Added

- `GetCurrentGameLanguage` (and Steam API name helper) in every engine binding ([#4](https://github.com/CuratedGames/curated-sdk/pull/4))

### Changed

- Copyright and trademark notice: ABELA Corp ([#3](https://github.com/CuratedGames/curated-sdk/pull/3))

## [1.1.0] - 2026-10-22

### Added

- Multi-engine SDK: launch contract v1 and Unity, Godot, Unreal, RPG Maker bindings ([#2](https://github.com/CuratedGames/curated-sdk/pull/2))

### Changed

- Docs: remove self-referential GitHub URL mentions ([#1](https://github.com/CuratedGames/curated-sdk/pull/1))

## [1.0.0] - 2026-10-18

### Added

- Initial Curated.Sdk public API: launcher auth, entitlements, achievements, Cloud Save, friends and presence

[Unreleased]: https://github.com/CuratedGames/curated-sdk/compare/v1.11.0...HEAD
[1.11.0]: https://github.com/CuratedGames/curated-sdk/compare/v1.10.3...v1.11.0
[1.10.3]: https://github.com/CuratedGames/curated-sdk/compare/v1.10.0...v1.10.3
[1.10.0]: https://github.com/CuratedGames/curated-sdk/compare/v1.9.0...v1.10.0
[1.9.0]: https://github.com/CuratedGames/curated-sdk/compare/v1.8.0...v1.9.0
[1.8.0]: https://github.com/CuratedGames/curated-sdk/compare/v1.7.1...v1.8.0
[1.7.1]: https://github.com/CuratedGames/curated-sdk/compare/v1.7.0...v1.7.1
[1.7.0]: https://github.com/CuratedGames/curated-sdk/compare/v1.6.0...v1.7.0
[1.6.0]: https://github.com/CuratedGames/curated-sdk/compare/v1.5.0...v1.6.0
[1.5.0]: https://github.com/CuratedGames/curated-sdk/compare/v1.4.1...v1.5.0
[1.4.1]: https://github.com/CuratedGames/curated-sdk/compare/v1.4.0...v1.4.1
[1.4.0]: https://github.com/CuratedGames/curated-sdk/compare/v1.2.0...v1.4.0
[1.2.0]: https://github.com/CuratedGames/curated-sdk/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/CuratedGames/curated-sdk/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/CuratedGames/curated-sdk/releases/tag/v1.0.0
