# Content Builder

In order to playtest and release your game, you need to upload builds into depots of the application and set them live in one or more release channels.
The `curated-content-builder` uploads your game files into a depot of an app you own. A build script records the app, the depot, and the folder of game files. After you sign in once, you can use `prepare_client_build_for_Curated.sh` (which you can find below) to automatically download the latest
content builder and make it run that upload for you. You then set the build live in the administration panel.

## Download

::: tip
`prepare_client_build_for_Curated.sh` downloads the Windows binary for you. Refer to this section when
you want the Linux binary, or when you run `curated-content-builder` yourself.
:::

Take the binary from [Releases](https://github.com/CuratedGames/curated-sdk/releases/tag/%SDK_TAG%):
`curated-content-builder-windows-x64.exe` or `curated-content-builder-linux-x64`. Or build it
(Rust 1.89+):

```bat
cd tooling\content-builder
cargo build --release
```

## Sign in

Pass the account password with `--password`:

```bat
curated-content-builder.exe login --login you@studio.com --password "your password"
```

Leave `--password` off to type the password at the `Password:` prompt:

```bat
curated-content-builder.exe login --login you@studio.com
```

In bash, `!` inside double quotes is history expansion. Make sure to single-quote a password that contains `!`:

```bash
curated-content-builder login --login you@studio.com --password 'secret!'
```

`login` also reads `CURATED_PASSWORD` (and `CURATED_LOGIN`, `CURATED_EMAIL`, or
`CURATED_USERNAME`) when the matching flag is absent. See [Environment variables](#environment-variables).

The session is saved to `%USERPROFILE%\.curated\credentials.json`
(`~/.curated/credentials.json` elsewhere). Later commands, including the upload inside
`prepare_client_build_for_Curated.sh`, use that saved session. Check it with `whoami`, remove it
with `logout`.

## Prepare the build script

A build script is a TOML file of upload settings. The content-builder's `upload --script <file>` reads it, so the configuration of the app, depot, and folder of game files stays in one place. Paths in the file are relative to the
script file.

`prepare_client_build_for_Curated.sh` runs `upload --script simple_app_build.toml`, so that file
has to sit in the `Curated` folder described in the next section. You can also call `upload`
with flags and skip the file. Both are under [Upload](#upload).

| Field | Required | What it sets |
| --- | --- | --- |
| `app_id` | yes | App you own. |
| `content_root` | yes | Folder of game files to upload. |
| `version` | yes | Version label shown in the admin. `--version` on the upload replaces it for that run. The shell script passes your argument as `--version`. |
| `depot_id` | no | Depot ID `<app_id>_<NN>`. When omitted, the build goes to the base depot `<app_id>_00`. |
| `desc` | no | Description stored with the build. |
| `build_output` | no | Staging folder. Blobs go under `<build_output>/.cas-staging`. When omitted, staging is `output` next to the content folder. |
| `[[depots]]` | no | When top-level `depot_id` is omitted, the first entry's `depot_id` is used. |

`local_path`, `depot_path`, and `recursive` may stay inside `[[depots]]`. The upload sends every
file under `content_root`, including subfolders, and keeps each file's path.

A flag on the `upload` command replaces the same field in the script: `--app-id`, `--content`,
`--version`, `--depot-id`, `--desc`, `--build-output`.

Every depot has an ID `<app_id>_<NN>`. `<app_id>_00` is the base depot.

```bat
curated-content-builder.exe list-depots --app-id 1000
```

The same IDs are in the admin under [Game Build > Depots](/admin/game-build/depots).

This is the example script. `content_root = "../content"` and `build_output = "../output"` are
paths relative to the TOML file.

<<< @/../tooling/content-builder/examples/simple_app_build.toml#script{toml}

## Organize your build environment

It's recommended to group developer tools in the game repository under a `DevTools` folder, which is a good practice that helps keep things organized. If you setup a DevTools folder in this way, you'll benefit from the automation of `prepare_client_build_for_Curated.sh` . The example TOML above points `content_root` at
`../content` and `build_output` at `../output`, which are the folders beside `Curated`.

```text
DevTools/
├── prepare_client_build_for_Curated.sh
├── Curated/
│   ├── simple_app_build.toml
│   └── prebuilt/
│       └── curated-content-builder.exe
├── content/
│   └── (the built game files)
└── output/
```

- `prepare_client_build_for_Curated.sh` sits in `DevTools`, beside `Curated`.
- `simple_app_build.toml` sits in `Curated`. Replace that name in the shell script if your build script uses another file name.
- The built game files sit in `DevTools/content`, because the example sets `content_root = "../content"`.
- `DevTools/output` is the staging folder from `build_output = "../output"`.
- `Curated/prebuilt/curated-content-builder.exe` is created when the shell script runs. It downloads the Windows builder there.

## Upload

::: tip
Sign in before either example. Both use the session saved by [Sign in](#sign-in).
:::

### prepare_client_build_for_Curated.sh

The bash script below is `prepare_client_build_for_Curated.sh`, a useful example script that automates most of the upload work for you and that you can extend or modify to meet your needs. You don't have to use it, but it can make uploading to crated as simple as running one command.

The version of the script below starts in the folder that contains the script, then enters `./Curated`, where the build script lives, and downloads `curated-content-builder-windows-x64.exe`. 

::: tip
On macOS or Linux, use the Linux binary from [Download](#download) instead and rever to the "Content Builder" section below.
:::

<<< @/public/prepare_client_build_for_Curated.sh{bash}

From `DevTools`, after you are signed in, it downloads the Windows Content Builder into `Curated/prebuilt` and uploads `Curated/simple_app_build.toml` with the version you pass:

```bash
chmod +x prepare_client_build_for_Curated.sh
./prepare_client_build_for_Curated.sh 1.2.3
```

Replace `1.2.3` with your build version. That argument is the `--version` sent to `upload`, so it
replaces `version` in the TOML for this run.
`chmod +x` is needed only the first time to grant execution permissions to the script. Git Bash and WSL on Windows use the same two commands. From PowerShell, if `bash` is Git Bash:

```powershell
bash .\prepare_client_build_for_Curated.sh 1.2.3
```
### Content Builder

Run `upload` yourself when you already have the binary. From `DevTools`, with the example layout:

```bat
curated-content-builder.exe upload --script Curated\simple_app_build.toml --version 1.2.3
```

The same upload with flags, and no build script:

```bat
curated-content-builder.exe upload ^
  --app-id 1000 ^
  --depot-id 1000_00 ^
  --content C:\game\content ^
  --version 1.2.3
```

Without `--depot-id` and without `depot_id` in a script, the build goes to the base depot
`<app_id>_00`.

What happens:

1. Checks the depot ID and that you own the app.
2. Asks Curated which files it does not have yet, in small batches (`Checked 500/6162 objects`).
3. Uploads only those files, several at a time, straight to the object store. Files larger than
   the size the server sets (8 MiB today) go up in parts, so no single request carries more
   than one part. Each finished file prints `Uploaded object <n>/<total>`, and a
   `Still uploading` line appears every 15 seconds while a large file is on its way.
4. Registers the build on the depot. Set it live in the admin, in the next section.

### Slow connections and timeouts

Every request is retried on its own with a growing pause (1, 2, 4, 8 and 16 seconds) when the
connection drops, a request times out, or Curated answers with HTTP 5xx, 429 or Cloudflare's
524. Each retry prints the step and the attempt number. You do not need to change any setting
for a slow or unstable connection.

If a step still fails after its retries, the error names that step. Run the same command again:
files that already reached Curated are skipped, so the upload continues where it stopped. If
the same step keeps failing, send the error to Curated support.

`--concurrency` sets how many files upload at the same time (default: picked from a short
bandwidth test). It does not affect timeouts.

## Set the build live

Open [Game Build > Builds](/admin/game-build/builds) in the admin, pick **Default** or **Beta**,
and set the build live on that channel.

## Environment variables

Content Builder reads these variables itself when the command starts. A flag on that command
wins over the variable of the same setting. The `prepare_client_build_for_Curated.sh` does not read them. The shell script only passes `--script` and `--version`. The builder it starts then reads the variables, and uses the session file from `login` when `CURATED_TOKEN` is unset.

| Variable | Read by | What it fills |
| --- | --- | --- |
| `CURATED_LOGIN` | `login` | `--login` |
| `CURATED_EMAIL` | `login` | `--email` |
| `CURATED_USERNAME` | `login` | `--username` |
| `CURATED_PASSWORD` | `login` | `--password`. With neither this variable nor `--password`, `login` prompts when the terminal can read a password. |
| `CURATED_API_BASE` | `login`, `list-depots`, `upload` | `--api-base`. On `list-depots` and `upload`, an unset variable uses the API origin saved at login. |
| `CURATED_TOKEN` | `list-depots`, `upload` | `--token`. When unset, those commands use the token saved by `login`. |
| `CURATED_DEPOT_ID` | `upload` | `--depot-id`. This wins over `depot_id` in the build script. |
| `CURATED_CREDENTIALS_PATH` | `login`, `logout`, `whoami`, `list-depots`, `upload` | Path of the session file, read when the command loads or saves that file. Default `%USERPROFILE%\.curated\credentials.json` (`~/.curated/credentials.json` elsewhere). |

`login` takes `--login`, then `--email`, then `--username` when more than one identity is set.
The default API origin is `https://api.curated.games`.

All flags: [Content Builder CLI reference](/reference/content-builder).
