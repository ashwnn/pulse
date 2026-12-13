# pulse

Check your coding subscription quotas from the terminal. Pulse shows usage, reset times, observed burn rates, and estimated runway for Claude, Codex, OpenCode Go, Grok Build, Google Antigravity CLI, and Devin CLI.

![pulse quick view showing quota bars, resets and burn rates for each provider](docs/pulse.png)

*Data shown is illustrative.*

## Install

You need Rust and Cargo. Install the CLI first, and make sure Cargo's bin directory is on your PATH:

```sh
cargo install --git https://github.com/ashwnn/pulse --locked pulse-quota
pulse --help
```

## Use

```sh
pulse                     # graphical glance at all providers
pulse grok                # one provider
pulse more                # history, value and forecasts (default 30 days)
pulse report claude --period 4w --json
pulse record              # quiet sampler for cron or Task Scheduler
pulse config              # create/show pricing configuration
pulse codex --json        # machine-readable current usage
pulse --alert --threshold 90
```

Provider filters and `--json` work with each command. `more` accepts periods from 1 to 365 days (`7d`, `4w`). Value and forecasts are estimates based on sampled quota percentages, not token costs.

The quick view ranks providers by soonest reset, separates them with a line, and colours the rank red within 6 hours and yellow within 24 hours.

The default alert threshold is 80% used. Alert mode prints only matching windows and exits successfully if a provider is unavailable. Normal mode reports errors and exits successfully if at least one provider returned a window.

Burn is the change in quota used, in percentage points per hour, between two readings at least one minute apart. Runway estimates time to 100% at that rate. These are estimates, not token costs or guarantees. Pulse does not compare readings across different reset times or credentials. After a reset, token change, or first reading, it needs another sample. A zero burn rate has no runway estimate.

## Credentials

Pulse reads the following credentials and does not refresh or modify them. Expired tokens are reported; open the relevant client to refresh them. Antigravity authentication is handled by the `agy` CLI:

- Claude: `CLAUDE_CODE_OAUTH_TOKEN`, or `$CLAUDE_CONFIG_DIR/.credentials.json` (default `~/.claude/.credentials.json`).
- Codex: `PULSE_CODEX_TOKEN`, or `$CODEX_HOME/auth.json` (default `~/.codex/auth.json`).
- OpenCode Go: `PULSE_OPENCODE_TOKEN`, `OPENCODE_API_KEY`, or the `opencode-go` (then `opencode`) entry in `${XDG_DATA_HOME:-~/.local/share}/opencode/auth.json`. Use a key for a workspace with a Go subscription. Other OpenCode providers are not currently supported.
- Grok Build: `PULSE_GROK_TOKEN`, or the xAI OAuth entry in `$GROK_HOME/auth.json` (default `~/.grok/auth.json`). Pulse reads the shared credit usage percentage from the Grok Build billing endpoint. It does not infer a quota from per-product usage or API keys.

- Antigravity: install and sign into the `agy` CLI. Pulse runs `agy --print /usage --output-format json` with automatic updates disabled. The CLI account may differ from the IDE account, and a signed-out CLI may open a login prompt. History uses an unverified `agy-cli` identity; readings are always fetched live, without burn rates.
- Devin CLI: `${XDG_DATA_HOME:-~/.local/share}/devin/credentials.toml`, created by Devin login. On Windows, if `XDG_DATA_HOME` is unset and the local-share file is absent, Pulse also checks `%APPDATA%\devin\credentials.toml`. Pulse sends the stored key to the HTTPS API server specified in that file, or `server.codeium.com` if omitted. It reads daily and weekly account quota, not per-model free-tier limits.

Claude installations using a system keychain require the environment variable. If a token expires, sign in again through the relevant client. The Devin and Grok billing endpoints and the Antigravity CLI JSON format are not stable public interfaces and may change. API-key billing is not represented by these subscription windows.

## Pricing

Run `pulse config`, then edit `$PULSE_CONFIG` or `${XDG_CONFIG_HOME:-~/.config}/pulse/config.toml`:

```toml
currency = "CAD"
providers = ["claude", "codex", "opencode", "antigravity"]
[subscriptions.claude]
plan = "Max 5x"
monthly = 140.0
```

Prices are monthly in the selected currency; no exchange-rate conversion is performed. CAD is the default.
The optional, nonempty `providers` list selects the default providers for every command; an explicit provider (or `all`) overrides it.

## History

Pulse stores quota snapshots, history and a SHA-256 credential fingerprint in `${XDG_CACHE_HOME:-~/.cache}/pulse`; history is `history.jsonl`. The cache contains no token. Changed windows are recorded at most once a minute; unchanged readings are recorded every 30 minutes. Harness hooks feed history automatically when they fetch fresh readings. Alert checks reuse a snapshot for up to two minutes, unless its reset has passed. Normal CLI checks fetch a fresh reading. Delete the cache directory to clear history.

For better coverage, sample every 15 minutes:

```sh
*/15 * * * * /path/to/pulse record
```

Windows Task Scheduler (runs hidden while signed in):

```powershell
$action = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\conhost.exe" -Argument "--headless `"$env:USERPROFILE\.cargo\bin\pulse.exe`" record"
$trigger = New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(15) -RepetitionInterval (New-TimeSpan -Minutes 15)
$principal = New-ScheduledTaskPrincipal -UserId ([Security.Principal.WindowsIdentity]::GetCurrent().Name) -LogonType Interactive -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable
Register-ScheduledTask -TaskName PulseRecord -Action $action -Trigger $trigger -Principal $principal -Settings $settings
```

## Harness alerts

Install the binary first. Each integration adds a quota warning to the model's context when a window reaches 80%. The model can account for remaining quota as it works. These are not desktop notifications, and a warning does not guarantee that the agent will mention it to you. Checks fail open and run only when the harness invokes the hook.

### Claude Code

In Claude Code, run:

```text
/plugin marketplace add ashwnn/pulse
/plugin install pulse@pulse
```

The plugin uses `UserPromptSubmit`. Restart Claude Code after installation.

### Codex

```sh
codex plugin marketplace add ashwnn/pulse
codex plugin add pulse@pulse
```

Alternatively, install Pulse from the local marketplace in the Codex desktop app. Review and trust its hook in `/hooks`. The hook runs on `UserPromptSubmit`. Plugin hooks require a Codex version that supports lifecycle hooks.

### OpenCode

For OpenCode's current plugin API, clone the repository and add the absolute path of its `opencode` directory to `~/.config/opencode/opencode.jsonc`:

```json
{"plugins": ["/absolute/path/to/pulse/opencode"]}
```

Restart the OpenCode service. The plugin adds alerts to model context. It requires the OpenCode version with the `@opencode/plugin` API.

## Adding a provider

Implement `Provider` in `src/providers/<id>.rs` (`id`, `name`, `sign_in`, `session`, `fetch`, and optionally `verified`), then add it to the registry generating `ALL` in `src/providers/mod.rs`. Use the shared helpers in `src/providers/common.rs`, add parser tests with a sample response, and document credentials in the Credentials section.

## License

MIT. See [LICENSE](LICENSE).
