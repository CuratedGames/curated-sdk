---
description: Ask a player to link their Curated account. Your server receives their Curated ID.
---

# Account Linking

A site can ask a player to link their Curated account. Curated asks the player to approve. Your server then receives that player's Curated ID, and nothing else about the account.

This is not a game sign-in. A game that needs a login token uses [OpenID Connect](./openid).

The endpoint is `https://api.curated.games/openid/login`.

## 1. Send the player to Curated

Redirect their browser to:

```
https://api.curated.games/openid/login?openid.ns=http://specs.openid.net/auth/2.0&openid.mode=checkid_setup&openid.realm=REALM&openid.return_to=RETURN_TO&openid.claimed_id=http://specs.openid.net/auth/2.0/identifier_select&openid.identity=http://specs.openid.net/auth/2.0/identifier_select
```

URL-encode every value.

- `openid.realm` is your site origin, for example `https://example.com`.
- `openid.return_to` is your callback on that same origin (same scheme, host, and port), for example `https://example.com/curated/callback`. It must be `https` (or `http://localhost` while you develop). Add a random `state` query parameter to it, and save that value on the player's session before the redirect.

## 2. The player approves

Curated asks the player to sign in when this browser has no Curated session, then shows your host and the line "This site will receive your Curated ID."

If the player cancels, the browser returns to `openid.return_to` with `openid.mode=cancel`.

## 3. Read the callback

Your callback receives `openid.*` query fields. Continue only when all of these are true:

- `openid.mode` is `id_res`
- `openid.op_endpoint` is `https://api.curated.games/openid/login`
- `openid.return_to` is your callback, including the same `state` you saved

## 4. Confirm with Curated

From your server, POST the callback's `openid.*` fields to `openid.op_endpoint` as `application/x-www-form-urlencoded`. Set `openid.mode` to `check_authentication` and leave every other field exactly as received. Form-encode the values. The signature contains `+`, `/` and `=`.

Do this within 5 minutes. A valid login answers, as plain text:

```
ns:http://specs.openid.net/auth/2.0
is_valid:true
```

Any other answer is not a login. A second check of the same callback answers `is_valid:false`.

## 5. Read the Curated ID

On `is_valid:true`, read `openid.claimed_id`. It looks like:

```
https://api.curated.games/openid/id/72057598332895237
```

The Curated ID is the last path segment. It is a 17-digit number. That is the only account fact this flow returns.

Save it on your user. To unlink, delete the value you saved.
